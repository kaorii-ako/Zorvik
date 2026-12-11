//! Agent loop: model -> tool calls -> permission -> run -> results, until the model answers without a call.
use crate::chat::{Client, Delta};
use crate::config::Config;
use crate::meter::Session;
use crate::tools;
use serde_json::{Value, json};
use std::path::Path;

/// User turns kept verbatim when compacting.
const KEEP_TURNS: usize = 2;
const SUMMARIZE: &str = "Compact everything above into ledger notes for yourself: the task(s), decisions and why, files changed, \
commands run and results, what is done and what is still open. Terse bullets, exact paths/names/errors. No tool calls.";

pub enum Event<'a> {
    Delta(Delta<'a>),
    Call(&'a str, &'a Value),
    /// Tool output + harness time for the call (parse, check, permit, dispatch), excluding the tool run and any ask.
    Result(&'a str, std::time::Duration),
    Step(crate::meter::Turn),
    /// Harness notice for the user (e.g. compaction), not model output.
    Note(&'a str),
}

#[derive(PartialEq, Debug)]
pub enum Verdict {
    Run,
    Ask(String),
    Deny(String),
}

/// Deny rule > dangerous (always ask) > allow rule > mode.
pub fn permit(cfg: &Config, root: &Path, name: &str, args: &Value) -> Verdict {
    permit_mode(cfg, root, name, args, &cfg.mode)
}

/// Same as `permit` but with an explicit mode, so `/mode` can switch mid-session.
pub fn permit_mode(cfg: &Config, root: &Path, name: &str, args: &Value, mode: &str) -> Verdict {
    let hit = |rules: &[String]| {
        rules.iter().any(|r| {
            if let Some(prefix) = r.strip_prefix("bash:") {
                name == "bash"
                    && args["command"]
                        .as_str()
                        .unwrap_or("")
                        .trim_start()
                        .starts_with(prefix)
            } else if let Some(sub) = r.strip_prefix("path:") {
                // shortcut: write/edit/patch only; a bash command writing the file isn't caught (bench checks git diff).
                tools::write_paths(name, args)
                    .iter()
                    .any(|p| p.contains(sub))
            } else {
                r == name
            }
        })
    };
    if hit(&cfg.deny) {
        return Verdict::Deny(format!("{name} denied by config"));
    }
    if let Some(why) = tools::danger(root, name, args) {
        return Verdict::Ask(why);
    }
    let read_only = tools::READ_ONLY.contains(&name);
    match (hit(&cfg.allow), mode) {
        (true, _) | (_, "auto") => Verdict::Run,
        (_, "reads") if read_only => Verdict::Run,
        _ => Verdict::Ask(format!("{name} {}", short(args))),
    }
}

fn short(v: &Value) -> String {
    let s = v
        .get("command")
        .or(v.get("path"))
        .map_or(v.to_string(), |c| c.as_str().unwrap_or("").to_string());
    if s.len() > 200 {
        format!("{}…", &s[..s.floor_char_boundary(200)])
    } else {
        s
    }
}

pub struct Agent<'a> {
    pub client: &'a Client,
    pub cfg: &'a Config,
    pub root: &'a Path,
    pub msgs: Vec<Value>,
    pub session: Session,
    /// Calls the server/model got wrong: unparsable args, unknown tool, missing field, or a call left as raw text.
    pub malformed: u32,
    pub calls: u32,
    /// Working-tree checkpoints for undo; None if git is unavailable.
    pub ckpt: Option<crate::checkpoint::Checkpoints>,
    /// Plan mode: only read-only tools run.
    pub plan_only: bool,
    /// `/mode` override for this session; None = use cfg.mode.
    pub mode_override: Option<String>,
    /// Context window; a request past cfg.compact_at of it triggers compaction.
    pub ctx: u32,
    pub skills: Vec<crate::skills::Skill>,
    pub mcp: Option<crate::mcp::Mcp>,
    /// Ledger id for this agent's entries: "main" or a swarm task id.
    pub id: String,
    /// Files signature when the repo map was last sent; the map is resent only when it changes.
    pub map_sig: Option<u64>,
}

impl Agent<'_> {
    /// One user turn; returns the model's final text. `ask` returns true to approve a call.
    /// Checkpoints the tree before the turn's first edit batch and again at turn end, for undo.
    pub fn turn(
        &mut self,
        input: &str,
        ask: &mut dyn FnMut(&str) -> bool,
        on: &mut dyn FnMut(Event),
    ) -> Result<String, String> {
        self.session.start_turn();
        let mut before = None;
        if let Some(c) = &mut self.ckpt {
            c.n += 1;
        }
        let r = self.steps(input, &mut before, ask, on);
        if let (Some(c), Some(b)) = (&mut self.ckpt, before) {
            let after = c.snapshot()?;
            if after != b {
                c.turns.push((c.n, b, after));
            }
        }
        r
    }

    fn steps(
        &mut self,
        input: &str,
        before: &mut Option<String>,
        ask: &mut dyn FnMut(&str) -> bool,
        on: &mut dyn FnMut(Event),
    ) -> Result<String, String> {
        // Dynamic context (repo map) rides in the user message so the system + tools prefix stays cached.
        let sig = (self.cfg.map_tokens > 0).then(|| crate::repomap::signature(self.root));
        let map = if sig.is_some() && sig != self.map_sig {
            self.map_sig = sig;
            crate::repomap::map(
                self.root,
                input,
                self.cfg.map_tokens.min(self.ctx as usize / 16).max(64),
            )
        } else {
            String::new()
        };
        let content = if map.is_empty() {
            input.to_string()
        } else {
            format!("{input}\n\n<repo-map>\n{map}</repo-map>")
        };
        self.msgs.push(json!({"role": "user", "content": content}));
        let tools = tools::schemas();
        for _ in 0..self.cfg.max_steps {
            let (text, calls, turn) = self
                .client
                .stream(&self.msgs, Some(&tools), |d| on(Event::Delta(d)))?;
            self.session.turns.push(turn);
            on(Event::Step(turn));
            let full =
                (turn.prompt + turn.generated) as f32 > self.cfg.compact_at * self.ctx as f32;
            // A call the parser missed shows up as raw template text.
            if calls.is_empty() && (text.contains("<tool_call>") || text.contains("<function=")) {
                self.malformed += 1;
            }
            let mut msg = json!({"role": "assistant", "content": text});
            if !calls.is_empty() {
                msg["tool_calls"] = calls.clone().into();
            }
            self.msgs.push(msg);
            if calls.is_empty() {
                return Ok(self.msgs.last().unwrap()["content"]
                    .as_str()
                    .unwrap_or("")
                    .to_string());
            }
            let edits = calls
                .iter()
                .any(|c| !tools::READ_ONLY.contains(&c["function"]["name"].as_str().unwrap_or("")));
            if let (Some(c), None, true, false) = (&self.ckpt, &*before, edits, self.plan_only) {
                *before = Some(c.snapshot()?);
            }
            for c in &calls {
                self.calls += 1;
                let t0 = std::time::Instant::now();
                let mut ext = std::time::Duration::ZERO;
                let name = c["function"]["name"].as_str().unwrap_or("");
                let raw = c["function"]["arguments"].as_str().unwrap_or("");
                let args: Value = serde_json::from_str(if raw.is_empty() { "{}" } else { raw })
                    .unwrap_or(Value::Null);
                on(Event::Call(name, &args));
                let out = match tools::check(name, &args) {
                    Err(e) => {
                        self.malformed += 1;
                        format!("error: malformed call: {e}")
                    }
                    Ok(()) if self.plan_only && !tools::READ_ONLY.contains(&name) => {
                        "error: plan mode: read-only tools only; reply with the plan".into()
                    }
                    Ok(()) => match tools::hooks(
                        self.root,
                        &self.cfg.hooks.pre_tool,
                        &json!({"event": "pre_tool", "tool": name, "args": args}),
                    )
                    .map(|_| {
                        let mode = self
                            .mode_override
                            .as_deref()
                            .unwrap_or(self.cfg.mode.as_str());
                        permit_mode(self.cfg, self.root, name, &args, mode)
                    }) {
                        Err(e) => format!("error: blocked by {e}"),
                        Ok(Verdict::Deny(why)) => format!("error: {why}"),
                        Ok(Verdict::Ask(why))
                            if {
                                let t = std::time::Instant::now();
                                let ok = ask(&why);
                                ext += t.elapsed();
                                !ok
                            } =>
                        {
                            "error: user denied this call".into()
                        }
                        Ok(_) => {
                            let t = std::time::Instant::now();
                            let r = match name {
                                "load_skill" => crate::skills::load(
                                    &self.skills,
                                    args["name"].as_str().unwrap_or(""),
                                )
                                .and_then(tools::limit),
                                "tool_search" => Ok(self
                                    .mcp
                                    .as_ref()
                                    .map_or("no MCP servers connected".into(), |m| {
                                        m.search(args["query"].as_str().unwrap_or(""))
                                    }))
                                .and_then(tools::limit),
                                "mcp" => self
                                    .mcp
                                    .as_ref()
                                    .ok_or("no MCP servers connected".into())
                                    .and_then(|m| {
                                        m.call(args["tool"].as_str().unwrap_or(""), &args["args"])
                                    })
                                    .and_then(tools::limit),
                                "explore" if self.id == "explore" => {
                                    Err("explore is not available inside explore".into())
                                }
                                "explore" => crate::swarm::explore(
                                    self,
                                    args["question"].as_str().unwrap_or(""),
                                ),
                                _ => tools::run(self.root, name, &args),
                            };
                            let r = r.unwrap_or_else(|e| format!("error: {e}"));
                            ext += t.elapsed();
                            let ev = json!({"event": "post_tool", "tool": name, "args": args, "output": r});
                            match tools::hooks(self.root, &self.cfg.hooks.post_tool, &ev) {
                                Err(e) => format!("{r}\n{e}"),
                                Ok(()) => r,
                            }
                        }
                    },
                };
                on(Event::Result(&out, t0.elapsed() - ext));
                let out = if repeat(&self.msgs, name, &args, &out) {
                    "[same output as the identical earlier call above; nothing changed]".to_string()
                } else {
                    out
                };
                self.msgs
                    .push(json!({"role": "tool", "tool_call_id": c["id"], "content": out}));
            }
            if full && !self.drop_old_tools(turn.prompt + turn.generated, on) {
                self.compact(input, &tools, on)?;
            }
        }
        Err(format!("stopped after {} steps", self.cfg.max_steps))
    }
}

impl Agent<'_> {
    /// Summarize old messages into the ledger (also a "decision" entry in .zorvik/ledger.jsonl); keep the system
    /// prompt and the recent tail verbatim. The summary request reuses the cached prefix.
    /// First, cheaper step of compaction: stub out tool results before the kept tail. True if that brought the
    /// request under 60% of the context, so no summary is needed.
    pub fn drop_old_tools(&mut self, used: u64, on: &mut dyn FnMut(Event)) -> bool {
        let Some(cut) = cut(&self.msgs) else {
            return false;
        };
        let (mut n, mut freed) = (0, 0);
        for m in &mut self.msgs[1..cut] {
            let len = m["content"].as_str().map_or(0, str::len);
            if m["role"] == "tool" && len > 200 {
                m["content"] =
                    "[old tool result dropped to save context; rerun the call if needed]".into();
                n += 1;
                freed += len as u64 / 4;
            }
        }
        if n > 0 {
            on(Event::Note(&format!(
                "dropped {n} old tool results (~{freed} tokens)"
            )));
        }
        used.saturating_sub(freed) * 10 <= self.ctx as u64 * 6
    }

    pub fn compact(
        &mut self,
        task: &str,
        tools: &Value,
        on: &mut dyn FnMut(Event),
    ) -> Result<(), String> {
        let Some(cut) = cut(&self.msgs) else {
            return Ok(());
        };
        let mut req = self.msgs[..cut].to_vec();
        req.push(json!({"role": "user", "content": SUMMARIZE}));
        let (summary, _, turn) = self.client.stream(&req, Some(tools), |_| {})?;
        self.session.turns.push(turn);
        on(Event::Step(turn));
        crate::swarm::ledger_append(
            self.root,
            json!({"kind": "decision", "id": self.id, "text": summary}),
        );
        let n = cut - 1;
        self.msgs = splice(&self.msgs, cut, &summary, task);
        on(Event::Note(&format!(
            "compacted {n} messages into the ledger"
        )));
        Ok(())
    }
}

/// A read-only call with the same name, args and output is already in history.
fn repeat(msgs: &[Value], name: &str, args: &Value, out: &str) -> bool {
    if !matches!(name, "read" | "glob" | "grep" | "git") || out.len() < 100 {
        return false;
    }
    msgs.iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
        .filter(|c| {
            c["function"]["name"] == name
                && serde_json::from_str::<Value>(c["function"]["arguments"].as_str().unwrap_or(""))
                    .is_ok_and(|a| &a == args)
        })
        .any(|c| {
            msgs.iter()
                .any(|m| m["role"] == "tool" && m["tool_call_id"] == c["id"] && m["content"] == out)
        })
}

/// Where the verbatim tail starts: the KEEP_TURNS-th last user message, or, inside one long turn, the last
/// assistant message at least 4 messages from the end (never a tool result, which needs its call).
fn cut(msgs: &[Value]) -> Option<usize> {
    // A previous ledger (+ its ack) at the front doesn't count as old: re-summarizing only it is no progress.
    let floor = if msgs
        .get(1)
        .and_then(|m| m["content"].as_str())
        .is_some_and(|c| c.starts_with("Ledger ("))
    {
        3
    } else {
        1
    };
    let users: Vec<usize> = (0..msgs.len())
        .filter(|&i| msgs[i]["role"] == "user")
        .collect();
    match users.len().checked_sub(KEEP_TURNS).map(|k| users[k]) {
        Some(u) if u > floor => Some(u),
        // Start at floor + 2 so at least one exchange besides the task gets summarized.
        _ => (floor + 2..msgs.len().saturating_sub(3))
            .rev()
            .find(|&i| msgs[i]["role"] == "assistant"),
    }
}

/// System prompt untouched (cache prefix), then the summary, then the tail. If the cut is inside the current
/// turn, the task is repeated verbatim so it survives.
fn splice(msgs: &[Value], cut: usize, summary: &str, task: &str) -> Vec<Value> {
    let mid_turn = msgs[cut]["role"] == "assistant";
    let mut note = format!("Ledger (summary of earlier conversation, compacted):\n{summary}");
    const EARLIER: &str = "\n\nEarlier user messages (verbatim):\n";
    let users: Vec<String> = msgs[1..cut]
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .filter_map(|c| match c.strip_prefix("Ledger (") {
            Some(l) => l.split_once(EARLIER).map(|(_, u)| {
                u.split("\n\nCurrent task (verbatim")
                    .next()
                    .unwrap_or(u)
                    .to_string()
            }),
            None => {
                let c = c.split("\n\n<repo-map>").next().unwrap_or(c);
                Some(format!("- {}", &c[..c.floor_char_boundary(2000)]))
            }
        })
        .collect();
    if !users.is_empty() {
        note += &format!("{EARLIER}{}", users.join("\n"));
    }
    if mid_turn {
        note += &format!("\n\nCurrent task (verbatim, in progress):\n{task}");
    }
    let mut out = vec![msgs[0].clone(), json!({"role": "user", "content": note})];
    if !mid_turn {
        out.push(json!({"role": "assistant", "content": "Noted."}));
    }
    out.extend_from_slice(&msgs[cut..]);
    out
}

/// Numbered lines ("1. x" / "2) y") of a plan reply.
pub fn plan_steps(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start().trim_start_matches(['*', '#', ' ']);
            let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
            (rest.len() < l.len())
                .then(|| rest.strip_prefix(['.', ')']))
                .flatten()
                .map(|s| s.replace("**", "").trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn compaction_keeps_prefix_and_pairs() {
    let m = |r: &str, c: &str| json!({"role": r, "content": c});
    let sys = m("system", "S");
    // Several turns: cut at the 2nd-last user message.
    let mut msgs = vec![sys.clone()];
    for t in ["a", "b", "c"] {
        msgs.extend([
            m("user", t),
            m("assistant", "x"),
            m("tool", "r"),
            m("assistant", "done"),
        ]);
    }
    let c = cut(&msgs).unwrap();
    assert_eq!(msgs[c]["content"], "b");
    let out = splice(&msgs, c, "SUM", "c");
    assert_eq!(out[0], sys);
    assert_eq!(
        (out[2]["role"].as_str(), out[3]["content"].as_str()),
        (Some("assistant"), Some("b"))
    );
    // One long turn: cut at an assistant message, task kept, never starts the tail with a tool result.
    let mut msgs = vec![sys.clone(), m("user", "task")];
    for _ in 0..6 {
        msgs.extend([m("assistant", "call"), m("tool", "r")]);
    }
    let c = cut(&msgs).unwrap();
    assert_eq!(msgs[c]["role"], "assistant");
    assert_eq!(msgs.len() - c, 4);
    let out = splice(&msgs, c, "SUM", "task");
    assert_eq!(out[0], sys);
    assert!(out[1]["content"].as_str().unwrap().ends_with("task"));
    assert_eq!(out[2]["role"], "assistant");
    // Right after a compaction with two short turns: don't re-summarize only the ledger.
    let mut msgs = splice(&msgs, c, "SUM", "task");
    msgs.truncate(3);
    msgs.extend([
        m("user", "u1"),
        m("assistant", "a"),
        m("user", "u2"),
        m("assistant", "a"),
    ]);
    assert_eq!(cut(&msgs), None);
    // Nothing old enough: no cut.
    assert!(cut(&[sys, m("user", "t"), m("assistant", "a")]).is_none());
}

#[test]
fn plan_parse() {
    let t = "Plan:\n1. Read src/a.rs\n2) **Fix** bug\n  3. Run tests\nnote 4 things\n2024 was\n";
    assert_eq!(plan_steps(t), ["Read src/a.rs", "Fix bug", "Run tests"]);
}

#[test]
fn permissions() {
    let root = Path::new("/p");
    let mut cfg = Config {
        allow: vec!["bash:cargo test".into()],
        deny: vec!["write".into()],
        ..Config::default()
    };
    let p = |cfg: &Config, n: &str, a: Value| permit(cfg, root, n, &a);
    assert_eq!(p(&cfg, "read", json!({"path": "x"})), Verdict::Run);
    assert!(matches!(
        p(&cfg, "edit", json!({"path": "x"})),
        Verdict::Ask(_)
    ));
    assert!(matches!(
        p(&cfg, "write", json!({"path": "x"})),
        Verdict::Deny(_)
    ));
    cfg.deny = vec!["path:test_".into()];
    assert!(matches!(
        p(
            &cfg,
            "patch",
            json!({"files": [{"path": "a.py"}, {"path": "tests/test_a.rs"}]})
        ),
        Verdict::Deny(_)
    ));
    assert_eq!(
        p(&cfg, "bash", json!({"command": "cargo test -q"})),
        Verdict::Run
    );
    cfg.mode = "auto".into();
    assert_eq!(p(&cfg, "edit", json!({"path": "x"})), Verdict::Run);
    assert!(matches!(
        p(&cfg, "edit", json!({"path": "/etc/passwd"})),
        Verdict::Ask(_)
    ));
    assert!(matches!(
        p(&cfg, "bash", json!({"command": "sudo ls"})),
        Verdict::Ask(_)
    ));
    cfg.mode = "ask".into();
    assert!(matches!(
        p(&cfg, "read", json!({"path": "x"})),
        Verdict::Ask(_)
    ));
}

#[cfg(test)]
mod token_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};

    fn mock() -> (String, Arc<Mutex<Vec<Value>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut n = 0;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        n = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut b = vec![0; n];
                r.read_exact(&mut b).unwrap();
                g.lock().unwrap().push(serde_json::from_slice(&b).unwrap());
                let c = json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop","index":0}],"usage":{"prompt_tokens":10,"completion_tokens":1}});
                let mut s = s;
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {c}\n\ndata: [DONE]\n\n"
                );
            }
        });
        (url, got)
    }

    fn repo() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "zorvik-tok-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("lib.py"), "def add(a, b):\n    return a + b\n").unwrap();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&d)
            .status()
            .unwrap();
        d
    }

    #[test]
    fn prompt_prefix_is_byte_stable_across_turns() {
        let (url, got) = mock();
        let root = repo();
        let cfg = Config::default();
        let client = Client {
            url,
            api_key: None,
            model: "m".into(),
            slot: None,
        };
        let mut a = Agent {
            client: &client,
            cfg: &cfg,
            root: &root,
            msgs: vec![json!({"role": "system", "content": "S"})],
            session: Session::default(),
            malformed: 0,
            calls: 0,
            ckpt: None,
            plan_only: false,
            mode_override: None,
            ctx: 32768,
            skills: vec![],
            mcp: None,
            id: "main".into(),
            map_sig: None,
        };
        for q in ["what does add do", "and in lib.py?", "thanks"] {
            a.turn(q, &mut |_| false, &mut |_| {}).unwrap();
        }
        let reqs = got.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        for w in reqs.windows(2) {
            let (p, n) = (
                w[0]["messages"].as_array().unwrap(),
                w[1]["messages"].as_array().unwrap(),
            );
            assert_eq!(
                serde_json::to_string(&w[0]["tools"]).unwrap(),
                serde_json::to_string(&w[1]["tools"]).unwrap()
            );
            assert_eq!(
                serde_json::to_string(p).unwrap(),
                serde_json::to_string(&n[..p.len()]).unwrap()
            );
        }
        let user = |i: usize| {
            reqs[i]["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(user(0).contains("<repo-map>"));
        assert_eq!(user(1), "and in lib.py?");
        std::fs::write(
            root.join("lib.py"),
            "def add(a, b):\n    return b + a\n\ndef sub(a, b):\n    return a - b\n",
        )
        .unwrap();
        drop(reqs);
        a.turn("changed", &mut |_| false, &mut |_| {}).unwrap();
        let reqs = got.lock().unwrap();
        assert!(
            reqs[3]["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap()
                .contains("<repo-map>")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repeated_read_becomes_stub() {
        let big = "x".repeat(300);
        let args = json!({"path": "a.py"});
        let msgs = vec![
            json!({"role": "assistant", "tool_calls": [{"id": "1", "function": {"name": "read", "arguments": args.to_string()}}]}),
            json!({"role": "tool", "tool_call_id": "1", "content": big}),
        ];
        assert!(repeat(&msgs, "read", &args, &big));
        assert!(!repeat(&msgs, "read", &args, &format!("{big}y")));
        assert!(!repeat(&msgs, "read", &json!({"path": "b.py"}), &big));
        assert!(!repeat(&msgs, "bash", &args, &big));
    }

    #[test]
    fn compaction_drops_old_tools_first_and_keeps_user_messages() {
        let client = Client {
            url: "http://127.0.0.1:1".into(),
            api_key: None,
            model: "m".into(),
            slot: None,
        };
        let cfg = Config::default();
        let root = std::env::temp_dir();
        let m = |r: &str, c: &str| json!({"role": r, "content": c});
        let big = "y".repeat(40_000);
        let mut msgs = vec![m("system", "S")];
        for t in [
            "first ask\n\n<repo-map>\nmap</repo-map>",
            "second ask",
            "third ask",
        ] {
            msgs.extend([
                m("user", t),
                m("assistant", "x"),
                m("tool", &big),
                m("assistant", "done"),
            ]);
        }
        let mut a = Agent {
            client: &client,
            cfg: &cfg,
            root: &root,
            msgs,
            session: Session::default(),
            malformed: 0,
            calls: 0,
            ckpt: None,
            plan_only: false,
            mode_override: None,
            ctx: 32768,
            skills: vec![],
            mcp: None,
            id: "main".into(),
            map_sig: None,
        };
        let mut notes = vec![];
        assert!(
            a.drop_old_tools(25_000, &mut |e| if let Event::Note(n) = e {
                notes.push(n.to_string())
            })
        );
        assert!(notes[0].starts_with("dropped 1 old tool results"));
        assert!(a.msgs[3]["content"].as_str().unwrap().len() < 100);
        assert_eq!(a.msgs[11]["content"].as_str().unwrap().len(), 40_000);
        let c = cut(&a.msgs).unwrap();
        let out = splice(&a.msgs, c, "SUM", "third ask");
        let ledger = out[1]["content"].as_str().unwrap();
        assert!(
            ledger.contains("Earlier user messages (verbatim):\n- first ask")
                && !ledger.contains("<repo-map>")
        );
        let again = splice(&out, cut(&out).unwrap_or(3), "SUM2", "third ask");
        assert!(
            again[1]["content"]
                .as_str()
                .unwrap()
                .contains("- first ask")
        );
    }
}
