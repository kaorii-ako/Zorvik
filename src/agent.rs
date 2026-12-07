//! Agent loop: model -> tool calls -> permission -> run -> results, until the model answers without a call.
use crate::chat::{Client, Delta};
use crate::config::Config;
use crate::meter::Session;
use crate::tools;
use serde_json::{json, Value};
use std::path::Path;

const MAX_STEPS: usize = 60;

pub enum Event<'a> {
    Delta(Delta<'a>),
    Call(&'a str, &'a Value),
    Result(&'a str),
    Step(crate::meter::Turn),
}

#[derive(PartialEq, Debug)]
pub enum Verdict {
    Run,
    Ask(String),
    Deny(String),
}

/// Deny rule > dangerous (always ask) > allow rule > mode.
pub fn permit(cfg: &Config, root: &Path, name: &str, args: &Value) -> Verdict {
    let hit = |rules: &[String]| {
        rules.iter().any(|r| match r.strip_prefix("bash:") {
            Some(prefix) => name == "bash" && args["command"].as_str().unwrap_or("").trim_start().starts_with(prefix),
            None => r == name,
        })
    };
    if hit(&cfg.deny) {
        return Verdict::Deny(format!("{name} denied by config"));
    }
    if let Some(why) = tools::danger(root, name, args) {
        return Verdict::Ask(why);
    }
    let read_only = tools::READ_ONLY.contains(&name);
    match (hit(&cfg.allow), cfg.mode.as_str()) {
        (true, _) | (_, "auto") => Verdict::Run,
        (_, "reads") if read_only => Verdict::Run,
        _ => Verdict::Ask(format!("{name} {}", short(args))),
    }
}

fn short(v: &Value) -> String {
    let s = v.get("command").or(v.get("path")).map_or(v.to_string(), |c| c.as_str().unwrap_or("").to_string());
    if s.len() > 200 { format!("{}…", &s[..s.floor_char_boundary(200)]) } else { s }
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
}

impl Agent<'_> {
    /// One user turn; returns the model's final text. `ask` returns true to approve a call.
    /// Checkpoints the tree before the turn's first edit batch and again at turn end, for undo.
    pub fn turn(&mut self, input: &str, ask: &mut dyn FnMut(&str) -> bool, on: &mut dyn FnMut(Event)) -> Result<String, String> {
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

    fn steps(&mut self, input: &str, before: &mut Option<String>, ask: &mut dyn FnMut(&str) -> bool, on: &mut dyn FnMut(Event)) -> Result<String, String> {
        self.msgs.push(json!({"role": "user", "content": input}));
        let tools = tools::schemas();
        for _ in 0..MAX_STEPS {
            let (text, calls, turn) = self.client.stream(&self.msgs, Some(&tools), |d| on(Event::Delta(d)))?;
            self.session.turns.push(turn);
            on(Event::Step(turn));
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
                return Ok(self.msgs.last().unwrap()["content"].as_str().unwrap_or("").to_string());
            }
            let edits = calls.iter().any(|c| !tools::READ_ONLY.contains(&c["function"]["name"].as_str().unwrap_or("")));
            if let (Some(c), None, true, false) = (&self.ckpt, &*before, edits, self.plan_only) {
                *before = Some(c.snapshot()?);
            }
            for c in &calls {
                self.calls += 1;
                let name = c["function"]["name"].as_str().unwrap_or("");
                let raw = c["function"]["arguments"].as_str().unwrap_or("");
                let args: Value = serde_json::from_str(if raw.is_empty() { "{}" } else { raw }).unwrap_or(Value::Null);
                on(Event::Call(name, &args));
                let out = match tools::check(name, &args) {
                    Err(e) => {
                        self.malformed += 1;
                        format!("error: malformed call: {e}")
                    }
                    Ok(()) if self.plan_only && !tools::READ_ONLY.contains(&name) => "error: plan mode: read-only tools only; reply with the plan".into(),
                    Ok(()) => match permit(self.cfg, self.root, name, &args) {
                        Verdict::Deny(why) => format!("error: {why}"),
                        Verdict::Ask(why) if !ask(&why) => "error: user denied this call".into(),
                        _ => tools::run(self.root, name, &args).unwrap_or_else(|e| format!("error: {e}")),
                    },
                };
                on(Event::Result(&out));
                self.msgs.push(json!({"role": "tool", "tool_call_id": c["id"], "content": out}));
            }
        }
        Err(format!("stopped after {MAX_STEPS} steps"))
    }
}

/// Numbered lines ("1. x" / "2) y") of a plan reply.
pub fn plan_steps(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start().trim_start_matches(['*', '#', ' ']);
            let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
            (rest.len() < l.len()).then(|| rest.strip_prefix(['.', ')'])).flatten().map(|s| s.replace("**", "").trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn plan_parse() {
    let t = "Plan:\n1. Read src/a.rs\n2) **Fix** bug\n  3. Run tests\nnote 4 things\n2024 was\n";
    assert_eq!(plan_steps(t), ["Read src/a.rs", "Fix bug", "Run tests"]);
}

#[test]
fn permissions() {
    let root = Path::new("/p");
    let mut cfg = Config { allow: vec!["bash:cargo test".into()], deny: vec!["write".into()], ..Config::default() };
    let p = |cfg: &Config, n: &str, a: Value| permit(cfg, root, n, &a);
    assert_eq!(p(&cfg, "read", json!({"path": "x"})), Verdict::Run);
    assert!(matches!(p(&cfg, "edit", json!({"path": "x"})), Verdict::Ask(_)));
    assert!(matches!(p(&cfg, "write", json!({"path": "x"})), Verdict::Deny(_)));
    assert_eq!(p(&cfg, "bash", json!({"command": "cargo test -q"})), Verdict::Run);
    cfg.mode = "auto".into();
    assert_eq!(p(&cfg, "edit", json!({"path": "x"})), Verdict::Run);
    assert!(matches!(p(&cfg, "edit", json!({"path": "/etc/passwd"})), Verdict::Ask(_)));
    assert!(matches!(p(&cfg, "bash", json!({"command": "sudo ls"})), Verdict::Ask(_)));
    cfg.mode = "ask".into();
    assert!(matches!(p(&cfg, "read", json!({"path": "x"})), Verdict::Ask(_)));
}
