//! Core tools. Every call takes JSON args (already shaped by the schema grammar) and returns text for the model.
use crate::config::cache_dir;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Tools that never change project files; auto-approved in "reads" mode. `remember` only appends to the
/// capped memory file in .zorvik/, which undo and the project tree don't track.
pub const READ_ONLY: &[&str] = &[
    "read",
    "glob",
    "grep",
    "git",
    "remember",
    "load_skill",
    "tool_search",
    "explore",
];

/// Cross-session memory, loaded into the system prompt at session start.
pub const MEMORY: &str = ".zorvik/memory.md";
pub const MEMORY_CAP: usize = 4096;

const EDITS: &str = r#"{"type":"array","items":{"type":"object","properties":{"search":{"type":"string"},"replace":{"type":"string"}},"required":["search","replace"]}}"#;

/// OpenAI-style tool list. Fixed for the session so it stays in the cached prompt prefix.
pub fn schemas() -> Value {
    let edits: Value = serde_json::from_str(EDITS).unwrap();
    let f = |name: &str, desc: &str, props: Value, req: &[&str]| {
        json!({"type": "function", "function": {"name": name, "description": desc,
            "parameters": {"type": "object", "properties": props, "required": req}}})
    };
    json!([
        f(
            "read",
            "Read a file with line numbers. Use start/end (1-based, inclusive) for big files.",
            json!({"path": {"type": "string"}, "start": {"type": "integer"}, "end": {"type": "integer"}}),
            &["path"]
        ),
        f(
            "write",
            "Create or overwrite a whole file. For changes to existing files use edit.",
            json!({"path": {"type": "string"}, "content": {"type": "string"}}),
            &["path", "content"]
        ),
        f(
            "edit",
            "Replace text in one file. Each search must match exactly once; include enough context.",
            json!({"path": {"type": "string"}, "edits": edits}),
            &["path", "edits"]
        ),
        f(
            "patch",
            "Edit several files at once with search/replace blocks. All or nothing.",
            json!({"files": {"type": "array", "items": {"type": "object",
            "properties": {"path": {"type": "string"}, "edits": edits}, "required": ["path", "edits"]}}}),
            &["files"]
        ),
        f(
            "glob",
            "List files matching a glob, e.g. src/**/*.rs. Respects .gitignore.",
            json!({"pattern": {"type": "string"}}),
            &["pattern"]
        ),
        f(
            "grep",
            "Search file contents with a regex (ripgrep). Returns path:line:text.",
            json!({"pattern": {"type": "string"}, "path": {"type": "string"}, "glob": {"type": "string"}}),
            &["pattern"]
        ),
        f(
            "bash",
            "Run a shell command in the project root. timeout in seconds (default 120). background=true returns at once with a log path.",
            json!({"command": {"type": "string"}, "timeout": {"type": "integer"}, "background": {"type": "boolean"}}),
            &["command"]
        ),
        f(
            "git",
            "git status, diff or log.",
            json!({"cmd": {"type": "string", "enum": ["status", "diff", "log"]}, "path": {"type": "string"},
                 "staged": {"type": "boolean"}, "n": {"type": "integer"}}),
            &["cmd"]
        ),
        f(
            "remember",
            "Save one short fact for future sessions (project conventions, user preferences, gotchas). Not for task progress.",
            json!({"note": {"type": "string"}}),
            &["note"]
        ),
        f(
            "load_skill",
            "Load a skill's instructions (and its bundled file list) by name from the Skills list.",
            json!({"name": {"type": "string"}}),
            &["name"]
        ),
        f(
            "tool_search",
            "Get full schemas of MCP tools by keywords or exact server__tool names.",
            json!({"query": {"type": "string"}}),
            &["query"]
        ),
        f(
            "explore",
            "Read-only subagent for broad searches or many/big files; returns ≤300 words with path:line refs.",
            json!({"question": {"type": "string"}}),
            &["question"]
        ),
        f(
            "mcp",
            "Call an MCP tool (server__tool) found with tool_search; args must match its schema.",
            json!({"tool": {"type": "string"}, "args": {"type": "object"}}),
            &["tool"]
        ),
    ])
}

/// Args missing a required field or of the wrong shape. The agent counts these as malformed calls.
pub fn check(name: &str, args: &Value) -> Result<(), String> {
    let s = schemas();
    let t = s
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == name)
        .ok_or(format!("unknown tool {name}"))?;
    if !args.is_object() {
        return Err("arguments must be an object".into());
    }
    for r in t["function"]["parameters"]["required"].as_array().unwrap() {
        if args.get(r.as_str().unwrap()).is_none_or(Value::is_null) {
            return Err(format!("missing {r}"));
        }
    }
    Ok(())
}

/// Lexical join under root. shortcut: doesn't resolve symlinks, so a symlink inside the project can point out.
pub fn resolve(root: &Path, p: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in root.join(p).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Paths a write/edit/patch call writes.
pub fn write_paths<'a>(name: &str, args: &'a Value) -> Vec<&'a str> {
    match name {
        "write" | "edit" => vec![args["path"].as_str().unwrap_or("")],
        "patch" => args["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["path"].as_str())
            .collect(),
        _ => vec![],
    }
}

/// Why this call must always ask, even in full auto or when allowed.
pub fn danger(root: &Path, name: &str, args: &Value) -> Option<String> {
    let paths = match name {
        "write" | "edit" | "patch" => write_paths(name, args),
        "bash" => {
            let c = args["command"].as_str().unwrap_or("");
            let w: Vec<&str> = c.split_whitespace().collect();
            let has = |s: &str| w.contains(&s);
            let rm_r = has("rm")
                && w.iter().any(|a| {
                    a.starts_with('-')
                        && !a.starts_with("--")
                        && (a.contains('r') || a.contains('R'))
                });
            let force_push =
                has("push") && (has("-f") || w.iter().any(|a| a.starts_with("--force")));
            let bad = rm_r
                || force_push
                || has("sudo")
                || has("mkfs")
                || has("dd")
                || c.contains("reset --hard")
                || c.contains("clean -f")
                || c.contains("> /dev/sd");
            return bad.then(|| format!("dangerous command: {c}"));
        }
        _ => return None,
    };
    paths
        .into_iter()
        .find(|p| !resolve(root, p).starts_with(root))
        .map(|p| format!("write outside project: {p}"))
}

pub fn run(root: &Path, name: &str, a: &Value) -> Result<String, String> {
    let s = |k: &str| a[k].as_str().unwrap_or("");
    let out = match name {
        "read" => read(
            &resolve(root, s("path")),
            a["start"].as_u64(),
            a["end"].as_u64(),
        )?,
        "write" => {
            let p = resolve(root, s("path"));
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&p, s("content")).map_err(|e| format!("{}: {e}", p.display()))?;
            format!("wrote {}", s("path"))
        }
        "edit" => patch(root, &[json!({"path": a["path"], "edits": a["edits"]})])?,
        "patch" => patch(
            root,
            a["files"].as_array().map(Vec::as_slice).unwrap_or_default(),
        )?,
        "glob" => match cmd(
            root,
            "rg",
            &["--files", "--sort", "path", "-g", s("pattern")],
            30,
        ) {
            Err(_) => cmd(
                root,
                "find",
                &[
                    ".",
                    "-path",
                    &format!("./{}", s("pattern").replace("**/", "*")),
                    "-not",
                    "-path",
                    "./.git/*",
                ],
                30,
            )?,
            Ok(o) => o,
        },
        "grep" => {
            let path = if s("path").is_empty() { "." } else { s("path") };
            let mut args = vec!["-n", "--no-heading", "-S", "-e", s("pattern")];
            if !s("glob").is_empty() {
                args.extend(["-g", s("glob")]);
            }
            args.extend(["--", path]);
            match cmd(root, "rg", &args, 30) {
                // shortcut: plain grep fallback ignores glob and .gitignore; install ripgrep for the real thing.
                Err(_) => cmd(
                    root,
                    "grep",
                    &[
                        "-rnIE",
                        "--exclude-dir=.git",
                        "--exclude-dir=target",
                        "-e",
                        s("pattern"),
                        "--",
                        path,
                    ],
                    30,
                )?,
                Ok(o) => o,
            }
        }
        "bash" => {
            let secs = a["timeout"].as_u64().unwrap_or(120);
            if a["background"].as_bool() == Some(true) {
                let log = save("", "log")?;
                let f = std::fs::File::create(&log).map_err(|e| e.to_string())?;
                let mut bc = Command::new("sh");
                bc.args(["-c", s("command")])
                    .current_dir(root)
                    .stdin(Stdio::null())
                    .stdout(f.try_clone().map_err(|e| e.to_string())?)
                    .stderr(f);
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    bc.process_group(0);
                }
                let c = bc.spawn().map_err(|e| e.to_string())?;
                format!("started pid {}, output: {}", c.id(), log.display())
            } else {
                cmd(root, "sh", &["-c", s("command")], secs)?
            }
        }
        "git" => {
            let mut args: Vec<String> = match s("cmd") {
                "status" => vec!["status".into(), "--short".into(), "--branch".into()],
                "diff" if a["staged"].as_bool() == Some(true) => {
                    vec!["diff".into(), "--staged".into()]
                }
                "diff" => vec!["diff".into()],
                "log" => vec![
                    "log".into(),
                    "--oneline".into(),
                    format!("-n{}", a["n"].as_u64().unwrap_or(20)),
                ],
                c => return Err(format!("unknown git cmd {c}")),
            };
            if !s("path").is_empty() {
                args.extend(["--".into(), s("path").into()]);
            }
            cmd(
                root,
                "git",
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
                30,
            )?
        }
        "remember" => {
            let p = root.join(MEMORY);
            let old = std::fs::read_to_string(&p).unwrap_or_default();
            let line = format!("- {}\n", s("note").trim().replace('\n', " "));
            if old.len() + line.len() > MEMORY_CAP {
                return Err(format!(
                    "memory full ({} of {MEMORY_CAP} bytes); edit {MEMORY} to drop stale notes first",
                    old.len()
                ));
            }
            std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&p, old + &line).map_err(|e| e.to_string())?;
            "saved".into()
        }
        _ => return Err(format!("unknown tool {name}")),
    };
    limit(out)
}

fn read(p: &Path, start: Option<u64>, end: Option<u64>) -> Result<String, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (a, b) = (
        start.unwrap_or(1).max(1) as usize,
        end.unwrap_or(u64::MAX) as usize,
    );
    Ok(text
        .lines()
        .enumerate()
        .skip(a - 1)
        .take(b.saturating_sub(a - 1))
        .map(|(i, l)| format!("{}\t{l}\n", i + 1))
        .collect())
}

/// Apply search/replace blocks to every file in memory first; write only if all of them match exactly once.
fn patch(root: &Path, files: &[Value]) -> Result<String, String> {
    let mut staged = vec![];
    for f in files {
        let rel = f["path"].as_str().unwrap_or("");
        let p = resolve(root, rel);
        let mut text = std::fs::read_to_string(&p).map_err(|e| format!("{rel}: {e}"))?;
        for (i, e) in f["edits"].as_array().into_iter().flatten().enumerate() {
            let (search, replace) = (
                e["search"].as_str().unwrap_or(""),
                e["replace"].as_str().unwrap_or(""),
            );
            match text.matches(search).count() {
                1 if !search.is_empty() => text = text.replacen(search, replace, 1),
                0 => {
                    return Err(format!(
                        "{rel}: edit {} search not found; nothing written. Re-read the file.",
                        i + 1
                    ));
                }
                n => {
                    return Err(format!(
                        "{rel}: edit {} search matches {n} times; add context. Nothing written.",
                        i + 1
                    ));
                }
            }
        }
        staged.push((p, text));
    }
    for (p, text) in &staged {
        std::fs::write(p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(format!("edited {} file(s)", staged.len()))
}

/// Run hook commands in order with the event JSON as $1, 30 s each. Err(hook + output) at the first nonzero exit
/// or timeout (fail closed).
pub fn hooks(root: &Path, cmds: &[String], event: &Value) -> Result<(), String> {
    let ev = event.to_string();
    for h in cmds {
        let out = cmd(root, "sh", &["-c", h, "hook", &ev], 30)?;
        // cmd() marks a nonzero exit with a trailing "[exit <status>]".
        if out.ends_with(']') && out.rfind("[exit ").is_some() {
            return Err(format!("hook `{h}`: {}", out.trim()));
        }
    }
    Ok(())
}

/// Run a program with a timeout; stdout+stderr go to a file so a chatty child can't block on a full pipe.
fn cmd(root: &Path, prog: &str, args: &[&str], secs: u64) -> Result<String, String> {
    let log = save("", "out")?;
    let f = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(f.try_clone().map_err(|e| e.to_string())?)
        .stderr(f);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut c = cmd.spawn().map_err(|e| format!("{prog}: {e}"))?;
    let t = Instant::now();
    let status = loop {
        if let Some(s) = c.try_wait().map_err(|e| e.to_string())? {
            break s.code().map_or("killed".into(), |c| c.to_string());
        }
        if t.elapsed() > Duration::from_secs(secs) {
            #[cfg(unix)]
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &format!("-{}", c.id())])
                .status();
            let _ = c.kill();
            let _ = c.wait();
            break format!("timeout after {secs}s, killed");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
    let _ = std::fs::remove_file(&log);
    Ok(if status == "0" {
        out
    } else {
        format!("{out}[exit {status}]")
    })
}

fn save(text: &str, ext: &str) -> Result<PathBuf, String> {
    let dir = cache_dir().join("out");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = dir.join(format!("{n}.{ext}"));
    std::fs::write(&p, text).map_err(|e| e.to_string())?;
    Ok(p)
}

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
static MAX_LINES: AtomicUsize = AtomicUsize::new(80);
static MAX_BYTES: AtomicUsize = AtomicUsize::new(6000);

/// Tool output caps from config (`tool_max_lines`, `tool_max_bytes`); set once at startup.
pub fn set_limits(lines: usize, bytes: usize) {
    MAX_LINES.store(lines.max(4), Relaxed);
    MAX_BYTES.store(bytes.max(256), Relaxed);
}

/// Long output: head + tail for the model, full copy saved to disk for `read` by range.
pub fn limit(out: String) -> Result<String, String> {
    let lines: Vec<&str> = out.lines().collect();
    let (max_lines, max_bytes) = (MAX_LINES.load(Relaxed), MAX_BYTES.load(Relaxed));
    if !crate::config::cut() || (lines.len() <= max_lines && out.len() <= max_bytes) {
        return Ok(if out.is_empty() {
            "(no output)".into()
        } else {
            out
        });
    }
    let p = save(&out, "txt")?;
    let k = (max_lines / 3).max(1).min(lines.len() / 2);
    let w = (max_bytes / (2 * k.max(1))).clamp(40, 200);
    let cut = |l: &&str| {
        if l.len() > w {
            format!("{}…", &l[..l.floor_char_boundary(w)])
        } else {
            l.to_string()
        }
    };
    let head: Vec<String> = lines[..k].iter().map(cut).collect();
    let tail: Vec<String> = lines[lines.len() - k..].iter().map(cut).collect();
    Ok(format!(
        "{}\n[... {} lines omitted. Full output: {} — read it with start/end]\n{}",
        head.join("\n"),
        lines.len() - 2 * k,
        p.display(),
        tail.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_hook_blocks_one_path() {
        let root = std::env::temp_dir();
        let hook = vec![r#"case "$1" in *'"path":"secret.txt"'*) echo "secret.txt is protected"; exit 2;; esac"#.to_string()];
        let ev = |p: &str| json!({"event": "pre_tool", "tool": "write", "args": {"path": p, "content": "x"}});
        assert!(
            hooks(&root, &hook, &ev("secret.txt"))
                .unwrap_err()
                .contains("secret.txt is protected")
        );
        assert!(hooks(&root, &hook, &ev("other.txt")).is_ok());
    }

    #[test]
    fn edit_patch_danger_limit() {
        let root = std::env::temp_dir().join(format!("zorvik-t-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "one\ntwo\ntwo\n").unwrap();
        // ambiguous match writes nothing
        assert!(
            run(
                &root,
                "edit",
                &json!({"path": "a.txt", "edits": [{"search": "two", "replace": "2"}]})
            )
            .is_err()
        );
        // patch is all-or-nothing across files
        let bad = json!({"files": [{"path": "a.txt", "edits": [{"search": "one", "replace": "1"}]},
                                   {"path": "a.txt", "edits": [{"search": "zzz", "replace": ""}]}]});
        assert!(run(&root, "patch", &bad).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "one\ntwo\ntwo\n"
        );
        run(
            &root,
            "edit",
            &json!({"path": "a.txt", "edits": [{"search": "one\ntwo", "replace": "1\n2"}]}),
        )
        .unwrap();
        assert_eq!(
            run(
                &root,
                "read",
                &json!({"path": "a.txt", "start": 2, "end": 3})
            )
            .unwrap(),
            "2\t2\n3\ttwo\n"
        );

        assert!(danger(&root, "write", &json!({"path": "../x"})).is_some());
        assert!(danger(&root, "write", &json!({"path": "sub/../x"})).is_none());
        assert!(danger(&root, "bash", &json!({"command": "rm -rf build"})).is_some());
        assert!(
            danger(
                &root,
                "bash",
                &json!({"command": "git push --force-with-lease"})
            )
            .is_some()
        );
        assert!(danger(&root, "bash", &json!({"command": "cargo test --all"})).is_none());
        assert!(
            check("edit", &json!({"path": "a"})).is_err() && check("nope", &json!({})).is_err()
        );

        assert!(
            run(&root, "bash", &json!({"command": "sleep 5", "timeout": 1}))
                .unwrap()
                .contains("timeout")
        );
        let big = run(&root, "bash", &json!({"command": "seq 1 1000"})).unwrap();
        assert!(
            big.starts_with("1\n") && big.ends_with("1000") && big.contains("948 lines omitted")
        );
        let saved = big
            .split("Full output: ")
            .nth(1)
            .unwrap()
            .split(" — ")
            .next()
            .unwrap();
        assert_eq!(
            run(
                &root,
                "read",
                &json!({"path": saved, "start": 500, "end": 500})
            )
            .unwrap(),
            "500\t500\n"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
