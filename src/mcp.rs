//! MCP client (rmcp) for stdio and streamable-HTTP servers. Schemas are deferred: the system prompt lists
//! `server__tool: one line`, tool_search returns full schemas as a tool result, `mcp {tool, args}` calls one.
//! The tool list sent to the model never changes, so the cached prefix holds.
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, Tool};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{ConfigureCommandExt, StreamableHttpClientTransport, TokioChildProcess};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

type Client = RunningService<RoleClient, ()>;

pub struct Mcp {
    // Field order matters: servers drop (and kill their children) before the runtime.
    servers: Vec<(String, Client)>,
    pub tools: Vec<(String, Tool)>,
    /// One line per server that failed to start.
    pub errors: Vec<String>,
    rt: tokio::runtime::Runtime,
}

impl Drop for Mcp {
    fn drop(&mut self) {
        // Close in-runtime: rmcp's drop only spawns the kill, which a dropped runtime never runs (leaked children).
        let servers = std::mem::take(&mut self.servers);
        self.rt.block_on(async {
            let jobs = servers.into_iter().map(|(_, mut c)| {
                tokio::spawn(async move { c.close_with_timeout(Duration::from_secs(3)).await })
            });
            for j in jobs.collect::<Vec<_>>() {
                let _ = j.await;
            }
        });
    }
}

/// `mcpServers` from .zorvik/mcp.json, plus (if import) ~/.claude.json (user, then this project's entry) and
/// <root>/.mcp.json. Later wins on the same name.
pub fn configs(root: &Path, import: bool) -> Vec<(String, Value)> {
    let read = |p: std::path::PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or_default()
    };
    let mut all = vec![];
    if import {
        let cc = read(crate::config::home().join(".claude.json"));
        all.push(cc["mcpServers"].clone());
        all.push(cc["projects"][root.to_string_lossy().as_ref()]["mcpServers"].clone());
        all.push(read(root.join(".mcp.json"))["mcpServers"].clone());
    }
    all.push(read(root.join(".zorvik/mcp.json"))["mcpServers"].clone());
    let mut m = serde_json::Map::new();
    for v in all {
        if let Value::Object(o) = v {
            m.extend(o);
        }
    }
    m.into_iter()
        .filter(|(_, v)| v["disabled"] != true)
        .collect()
}

async fn start(root: &Path, v: &Value) -> Result<(Client, Vec<Tool>), String> {
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let svc = if let Some(url) = v["url"].as_str() {
        // shortcut: only the Authorization header is passed, and no OAuth flow; add custom_headers / auth when needed.
        let mut c = StreamableHttpClientTransportConfig::with_uri(url);
        if let Some(a) = v["headers"]["Authorization"].as_str() {
            c = c.auth_header(a.trim_start_matches("Bearer ").to_string());
        }
        ().serve(StreamableHttpClientTransport::from_config(c))
            .await
            .map_err(|x| e(&x))?
    } else {
        let prog = v["command"].as_str().ok_or("no command or url")?;
        // shortcut: ${VAR} expansion in args/env (Claude Code supports it) not done.
        let cmd = tokio::process::Command::new(prog).configure(|c| {
            c.args(
                v["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .current_dir(root);
            for (k, x) in v["env"].as_object().into_iter().flatten() {
                c.env(k, x.as_str().unwrap_or_default());
            }
        });
        let (t, _) = TokioChildProcess::builder(cmd)
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|x| e(&x))?;
        ().serve(t).await.map_err(|x| e(&x))?
    };
    let tools = svc.list_all_tools().await.map_err(|x| e(&x))?;
    Ok((svc, tools))
}

impl Mcp {
    /// Start every configured server in parallel (20 s each). None if nothing is configured.
    pub fn connect(root: &Path, import: bool) -> Option<Mcp> {
        let cfgs = configs(root, import);
        if cfgs.is_empty() {
            return None;
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .ok()?;
        let jobs: Vec<_> = cfgs
            .into_iter()
            .map(|(name, v)| {
                let root = root.to_path_buf();
                (
                    name,
                    rt.spawn(async move {
                        tokio::time::timeout(Duration::from_secs(20), start(&root, &v)).await
                    }),
                )
            })
            .collect();
        let mut m = Mcp {
            servers: vec![],
            tools: vec![],
            errors: vec![],
            rt,
        };
        let t = std::time::Instant::now();
        for (name, j) in jobs {
            match m.rt.block_on(j) {
                Ok(Ok(Ok((svc, tools)))) => {
                    eprintln!(
                        "mcp {name}: {} tools, {:.1}s",
                        tools.len(),
                        t.elapsed().as_secs_f64()
                    );
                    m.tools.extend(tools.into_iter().map(|t| (name.clone(), t)));
                    m.servers.push((name, svc));
                }
                Ok(Ok(Err(e))) => m.errors.push(format!(
                    "mcp {name} ({:.1}s): {e}",
                    t.elapsed().as_secs_f64()
                )),
                _ => m.errors.push(format!("mcp {name}: no answer in 20 s")),
            }
        }
        Some(m)
    }

    /// System prompt block: one line per tool, no schemas.
    pub fn index(&self) -> String {
        if self.tools.is_empty() {
            return String::new();
        }
        let mut s = "\n\n# MCP tools (deferred)\nSchemas are not loaded. Call tool_search to get the schema of the ones \
                     you need, then call them with mcp {tool, args}.\n"
            .to_string();
        for (srv, t) in &self.tools {
            let d = t
                .description
                .as_deref()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .trim();
            let d = if d.len() > 80 {
                &d[..d.floor_char_boundary(80)]
            } else {
                d
            };
            s += &format!("- {srv}__{}: {d}\n", t.name);
        }
        s
    }

    /// Full schemas of up to 5 tools ranked by query words hit (exact name = top).
    pub fn search(&self, query: &str) -> String {
        let q = query.to_lowercase();
        let words: Vec<&str> = q
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .filter(|w| !w.is_empty())
            .collect();
        let mut hits: Vec<(usize, &(String, Tool))> = self
            .tools
            .iter()
            .map(|t| {
                let full = format!("{}__{}", t.0, t.1.name).to_lowercase();
                let hay =
                    format!("{full} {}", t.1.description.as_deref().unwrap_or("")).to_lowercase();
                let exact = words
                    .iter()
                    .any(|w| *w == full || *w == t.1.name.to_lowercase());
                (
                    if exact {
                        1000
                    } else {
                        words.iter().filter(|w| hay.contains(**w)).count()
                    },
                    t,
                )
            })
            .filter(|(n, _)| *n > 0)
            .collect();
        hits.sort_by_key(|a| std::cmp::Reverse(a.0));
        let out: Vec<Value> = hits
            .iter()
            .take(5)
            .map(|(_, (srv, t))| json!({"tool": format!("{srv}__{}", t.name), "description": t.description, "parameters": *t.input_schema}))
            .collect();
        if out.is_empty() {
            format!("no MCP tool matches {query:?}")
        } else {
            serde_json::to_string_pretty(&out).unwrap_or_default()
        }
    }

    /// Call `server__tool`; text content joined, error results prefixed.
    pub fn call(&self, full: &str, args: &Value) -> Result<String, String> {
        let (srv, tool) = full
            .split_once("__")
            .ok_or(format!("tool must be server__name, got {full}"))?;
        let (_, c) = self
            .servers
            .iter()
            .find(|(n, _)| n == srv)
            .ok_or(format!("no MCP server {srv}"))?;
        let mut p = CallToolRequestParams::new(tool.to_string());
        if let Some(o) = args.as_object() {
            p = p.with_arguments(o.clone());
        }
        let r = self.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(120), c.call_tool(p)).await
        });
        let r = r
            .map_err(|_| "MCP call timed out after 120 s".to_string())?
            .map_err(|e| e.to_string())?;
        let v = serde_json::to_value(&r).map_err(|e| e.to_string())?;
        let text: Vec<String> = v["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                c["text"]
                    .as_str()
                    .map_or_else(|| c.to_string(), String::from)
            })
            .collect();
        let mut out = text.join("\n");
        if out.is_empty() {
            out = v["structuredContent"].to_string();
        }
        Ok(if v["isError"] == true {
            format!("error: {out}")
        } else {
            out
        })
    }
}

#[test]
fn search_and_index() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let schema = |p: &str| {
        std::sync::Arc::new(
            json!({"type": "object", "properties": {p: {"type": "string"}}})
                .as_object()
                .unwrap()
                .clone(),
        )
    };
    let tools = vec![
        (
            "pcb".to_string(),
            Tool::new(
                "route_trace",
                "Route a copper trace between pads.",
                schema("net"),
            ),
        ),
        (
            "pcb".to_string(),
            Tool::new("trace_width", "Get default trace width.", schema("layer")),
        ),
        (
            "cad".to_string(),
            Tool::new("make_box", "Create a box solid.", schema("size")),
        ),
    ];
    let m = Mcp {
        servers: vec![],
        tools,
        errors: vec![],
        rt,
    };
    let idx = m.index();
    assert!(
        idx.contains("- pcb__route_trace: Route a copper trace") && !idx.contains("properties")
    );
    let hits: Value = serde_json::from_str(&m.search("copper trace")).unwrap();
    assert_eq!(hits[0]["tool"], "pcb__route_trace");
    assert_eq!(hits[0]["parameters"]["properties"]["net"]["type"], "string");
    assert_eq!(hits.as_array().unwrap().len(), 2);
    let exact: Value = serde_json::from_str(&m.search("cad__make_box")).unwrap();
    assert_eq!(exact[0]["tool"], "cad__make_box");
    assert!(m.search("zzz").starts_with("no MCP tool"));
}
