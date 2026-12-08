use serde_json::json;
use std::io::{BufRead, Write};
use zorvik::agent::{plan_steps, Agent, Event};
use zorvik::checkpoint::Checkpoints;
use zorvik::{chat::{Client, Delta}, config, meter::Session, server};

// Stable prefix: never changes mid-session so the server reuses its KV cache. Dynamic text goes last.
const TERSE: &str = "Be terse: no preamble, no restating the task, no closing summary. Code and errors stay complete. ";
const SYSTEM: &str = "You are Zorvik, a coding agent working in the project at {root}. Be terse: no preamble, no restating the task, no closing summary. Code and errors stay complete. \
Use tools to inspect and change code: grep/glob to find, read with line ranges, edit with small search/replace blocks (never rewrite a whole file for a small change), bash to build and run tests. \
Verify fixes by running the tests. Paths are relative to the project root. \
Each request may end with a <repo-map> outline of relevant definitions (path, line, signature); use it to jump straight to code. \
Use remember to save durable facts for future sessions.";

/// SYSTEM + project instructions + cross-session memory. Read once at start: fixed for the session (cache prefix).
fn system(root: &std::path::Path, extra: &str) -> String {
    let mut s = SYSTEM.replace("{root}", &root.display().to_string());
    if !zorvik::config::cut() {
        s = s.replace(TERSE, "");
    }
    for f in ["ZORVIK.md", "CLAUDE.md", "AGENTS.md", zorvik::tools::MEMORY] {
        if let Ok(t) = std::fs::read_to_string(root.join(f)) {
            s += &format!("\n\n# {f}\n{}", t.trim());
        }
    }
    s + extra
}

fn main() {
    if let Err(e) = run() {
        eprintln!("zorvik: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let cfg = config::load(&root)?;
    let srv = server::start(&cfg)?;
    for l in &srv.report {
        eprintln!("{l}");
    }
    if let Some(task) = flag("--swarm") {
        let o = swarm(&cfg, &root, &srv, &task);
        println!("{}\nfiles: {}", o.text.trim(), o.files.join(", "));
        return if o.ok { Ok(()) } else { Err("swarm failed".into()) };
    }
    let client = Client { url: srv.url.clone(), api_key: cfg.api_key.clone(), model: srv.model.clone(), slot: None };
    let skills = zorvik::skills::scan(&root, cfg.claude_import);
    let mcp = zorvik::mcp::Mcp::connect(&root, cfg.claude_import);
    for e in mcp.iter().flat_map(|m| &m.errors) {
        eprintln!("WARN: {e}");
    }
    let extra = zorvik::skills::index(&skills) + &mcp.as_ref().map(|m| m.index()).unwrap_or_default();
    let mut agent = Agent {
        client: &client,
        cfg: &cfg,
        root: &root,
        msgs: vec![json!({"role": "system", "content": system(&root, &extra)})],
        session: Session::default(),
        malformed: 0,
        calls: 0,
        ckpt: Checkpoints::new(&root).map_err(|e| eprintln!("undo disabled: {e}")).ok(),
        plan_only: false,
        ctx: srv.ctx,
        skills,
        mcp,
        id: "main".into(),
    };
    let hook = |event: &str, cmds: &[String]| {
        if let Err(e) = zorvik::tools::hooks(&root, cmds, &json!({"event": event})) {
            eprintln!("WARN: {e}");
        }
    };
    hook("session_start", &cfg.hooks.session_start);
    if let Some(task) = flag("-p") {
        let r = headless(&mut agent, &custom(&root, &task).unwrap_or(task));
        hook("session_end", &cfg.hooks.session_end);
        return r;
    }
    let mut lines = std::io::stdin().lock().lines();
    eprintln!("permissions: {} | /help", cfg.mode);
    loop {
        eprint!("{}> ", agent.ckpt.as_ref().map_or(0, |c| c.n) + 1);
        let Some(line) = lines.next() else { break };
        let line = line.map_err(|e| e.to_string())?;
        match line.trim() {
            "" => {}
            "/exit" | "/quit" => break,
            "/stats" | "/cost" => stats(&agent),
            "/help" => help(&root),
            "/clear" => {
                agent.msgs.truncate(1);
                eprintln!("conversation cleared (undo history kept)");
            }
            "/compact" => {
                let task = agent.msgs.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("").to_string();
                let n = agent.msgs.len();
                match agent.compact(&task, &zorvik::tools::schemas(), &mut |_| {}) {
                    Ok(()) if agent.msgs.len() < n => eprintln!("compacted {n} -> {} messages", agent.msgs.len()),
                    Ok(()) => eprintln!("nothing to compact"),
                    Err(e) => eprintln!("error: {e}"),
                }
            }
            l if l == "/map" || l.starts_with("/map ") => print!("{}", zorvik::repomap::map(&root, &l[4..], cfg.map_tokens.max(1))),
            l if l == "/undo" || l.starts_with("/undo ") => undo(&mut agent, l[5..].trim()),
            l if l.starts_with("/plan ") => plan(&mut agent, l[6..].trim(), &mut lines),
            l if l.starts_with("/swarm ") => {
                let o = swarm(&cfg, &root, &srv, l[7..].trim());
                eprintln!("{}\nfiles: {}", o.text.trim(), o.files.join(", "));
                // The parent gets the summary + paths only, never the subagents' transcripts.
                agent.msgs.push(json!({"role": "user", "content": format!("(Subagents did: {l}\nResult: {}\nFiles: {})", o.text.trim(), o.files.join(", "))}));
            }
            input => match custom(&root, input) {
                Some(p) => drop(turn(&mut agent, &p, &mut lines)),
                // "/word" that isn't a command: likely a typo, don't send it. "/some/path ..." goes to the model.
                None if input.starts_with('/') && !input.split(' ').next().unwrap_or("")[1..].contains('/') => eprintln!("unknown command {input}, see /help"),
                None => drop(turn(&mut agent, input, &mut lines)),
            },
        }
    }
    stats(&agent);
    hook("session_end", &cfg.hooks.session_end);
    Ok(())
}

/// planner -> steps -> reviewer on one model, one slot per role. Restores saved slot states first (resume),
/// saves them after. Prints per-slot cache hits.
fn swarm(cfg: &config::Config, root: &std::path::Path, srv: &server::Server, task: &str) -> zorvik::swarm::Outcome {
    use zorvik::swarm::{Swarm, ROLES};
    let log = |s: &str| eprintln!("\x1b[2m{s}\x1b[0m");
    let sw = Swarm {
        cfg,
        root,
        url: srv.url.clone(),
        model: srv.model.clone(),
        api_key: cfg.api_key.clone(),
        ctx: srv.ctx,
        system: system(root, ""),
        slots: (0..srv.slots).map(|_| Default::default()).collect(),
        log: &log,
    };
    let restored = sw.restore();
    let o = sw.run(task);
    sw.save();
    for (i, m) in sw.slots.iter().enumerate() {
        let s = m.lock().unwrap();
        let roles: Vec<&str> = ROLES.iter().enumerate().filter(|(r, _)| r % srv.slots == i).map(|(_, r)| r.0).collect();
        let first = s.turns.first().map_or(0.0, |t| t.hit_pct());
        let restored = restored[i].map_or("none".into(), |n| format!("{n} tokens"));
        eprintln!("slot {i} ({}): {} calls, hit {:.0}% (first call {first:.0}%), restored {restored} | {}", roles.join("/"), s.turns.len(), s.total().hit_pct(), s.total());
    }
    o
}

type Lines = std::io::Lines<std::io::StdinLock<'static>>;

/// One interactive turn: stream text, show calls, ask y/N on stdin. Returns the final reply.
fn turn(agent: &mut Agent, input: &str, lines: &mut Lines) -> Option<String> {
    let mut out = std::io::stdout();
    let mut dim = false;
    let mut on = |e: Event| match e {
        Event::Delta(d) => {
            let (s, r) = match d {
                Delta::Text(s) => (s, false),
                Delta::Reasoning(s) => (s, true),
            };
            if r != dim {
                dim = r;
                let _ = write!(out, "{}", if r { "\x1b[2m" } else { "\x1b[0m\n" });
            }
            let _ = write!(out, "{s}");
            let _ = out.flush();
        }
        Event::Call(name, args) => eprintln!("\x1b[0m\n\x1b[36m● {name}\x1b[0m {}", summary(args)),
        Event::Result(r, _) => eprintln!("\x1b[2m  {}\x1b[0m", r.lines().next().unwrap_or("").chars().take(160).collect::<String>()),
        Event::Step(t) => eprintln!("\x1b[2m[{t}]\x1b[0m"),
        Event::Note(n) => eprintln!("\x1b[2m-- {n}\x1b[0m"),
    };
    let mut ask = |why: &str| {
        eprint!("\x1b[33mallow {why}? [y/N] \x1b[0m");
        matches!(lines.next(), Some(Ok(a)) if a.trim().eq_ignore_ascii_case("y"))
    };
    let r = agent.turn(input, &mut ask, &mut on);
    println!("\x1b[0m");
    r.map_err(|e| eprintln!("error: {e}")).ok()
}

fn undo(agent: &mut Agent, arg: &str) {
    let Some(c) = &mut agent.ckpt else { return eprintln!("undo unavailable: git not found") };
    let n = match arg {
        "" => None,
        a => match a.parse() {
            Ok(n) => Some(n),
            Err(_) => return eprintln!("usage: /undo [turn number]"),
        },
    };
    match c.undo(n) {
        Ok(n) => {
            eprintln!("reverted file changes of turn {n}");
            // Tell the model, or it will assume its edits are still there.
            agent.msgs.push(json!({"role": "user", "content": format!("(I reverted all file changes you made in turn {n}.)")}));
        }
        Err(e) => eprintln!("{e}"),
    }
}

/// Plan mode: read-only turn that returns numbered steps; user approves or edits; then one turn per step.
fn plan(agent: &mut Agent, task: &str, lines: &mut Lines) {
    agent.plan_only = true;
    let text = turn(agent, &format!("PLAN MODE. Inspect with read-only tools if needed, then reply with only a numbered list of concrete steps, one line each. Change nothing yet.\nTask: {task}"), lines);
    agent.plan_only = false;
    let mut steps = text.map(|t| plan_steps(&t)).unwrap_or_default();
    loop {
        if steps.is_empty() {
            return eprintln!("no plan steps");
        }
        tasks(&steps, 0);
        eprint!("run this plan? [y]es / [e]dit / [N]o ");
        match lines.next() {
            Some(Ok(a)) if a.trim().eq_ignore_ascii_case("y") => break,
            Some(Ok(a)) if a.trim().eq_ignore_ascii_case("e") => steps = edit(&steps),
            _ => return,
        }
    }
    for i in 0..steps.len() {
        tasks(&steps, i);
        if turn(agent, &format!("Do step {} of the plan: {}\nOnly this step; stop when it is done.", i + 1, steps[i]), lines).is_none() {
            return eprintln!("plan stopped at step {}", i + 1);
        }
    }
    tasks(&steps, steps.len());
}

fn tasks(steps: &[String], cur: usize) {
    for (i, s) in steps.iter().enumerate() {
        let m = if i < cur { "\x1b[32m[x]" } else if i == cur { "\x1b[33m[>]" } else { "[ ]" };
        eprintln!("{m} {}. {s}\x1b[0m", i + 1);
    }
}

/// Open the plan in $VISUAL/$EDITOR (default vi); empty or failed edit keeps the old plan.
fn edit(steps: &[String]) -> Vec<String> {
    let p = config::cache_dir().join("plan.md");
    let text: String = steps.iter().enumerate().map(|(i, s)| format!("{}. {s}\n", i + 1)).collect();
    let ed = std::env::var("VISUAL").or(std::env::var("EDITOR")).unwrap_or("vi".into());
    let ok = std::fs::create_dir_all(config::cache_dir()).is_ok()
        && std::fs::write(&p, text).is_ok()
        && std::process::Command::new("sh").arg("-c").arg(format!("{ed} \"$1\"")).arg("sh").arg(&p).status().is_ok_and(|s| s.success());
    let new = if ok { plan_steps(&std::fs::read_to_string(&p).unwrap_or_default()) } else { vec![] };
    if new.is_empty() { steps.to_vec() } else { new }
}

fn flag(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

/// `zorvik -p "task"`: one turn, one JSON object per line on stdout. Calls that would need a
/// y/N are denied (use mode = "auto" or allow rules for unattended runs).
fn headless(agent: &mut Agent, task: &str) -> Result<(), String> {
    let emit = |v: serde_json::Value| println!("{v}");
    let mut on = |e: Event| match e {
        Event::Delta(Delta::Text(s)) => emit(json!({"type": "text", "text": s})),
        Event::Delta(Delta::Reasoning(s)) => emit(json!({"type": "reasoning", "text": s})),
        Event::Call(name, args) => emit(json!({"type": "tool_call", "name": name, "args": args})),
        Event::Result(r, d) => emit(json!({"type": "tool_result", "output": r, "harness_us": d.as_micros() as u64})),
        Event::Step(t) => emit(turn_json("step", t)),
        Event::Note(n) => emit(json!({"type": "note", "text": n})),
    };
    let mut ask = |why: &str| {
        emit(json!({"type": "denied", "reason": why}));
        false
    };
    let r = agent.turn(task, &mut ask, &mut on);
    let mut done = turn_json("done", agent.session.total());
    done["ok"] = r.is_ok().into();
    done["tool_calls"] = agent.calls.into();
    done["malformed"] = agent.malformed.into();
    if let Err(e) = &r {
        done["error"] = e.as_str().into();
    }
    emit(done);
    r.map(|_| ())
}

const CMDS: &str = ".zorvik/commands";

/// `/name args` -> body of .zorvik/commands/name.md, `$ARGUMENTS` replaced by args (appended if absent).
fn custom(root: &std::path::Path, line: &str) -> Option<String> {
    let (name, args) = line.strip_prefix('/')?.split_once(' ').unwrap_or((&line[1..], ""));
    if name.is_empty() || name.contains(['/', '\\', '.']) {
        return None;
    }
    let body = std::fs::read_to_string(root.join(CMDS).join(format!("{name}.md"))).ok()?;
    let args = args.trim();
    Some(if body.contains("$ARGUMENTS") { body.replace("$ARGUMENTS", args) } else { format!("{}\n\n{args}", body.trim_end()) }.trim().to_string())
}

fn help(root: &std::path::Path) {
    eprintln!("/plan <task>  plan read-only, approve, run step by step\n/swarm <task>  planner/coder/reviewer subagents\n\
/undo [turn]  revert a turn's file changes\n/map [task]  print the repo map\n/compact  summarize old turns into the ledger\n\
/clear  drop the conversation\n/cost, /stats  token usage\n/help\n/exit");
    let mut names: Vec<String> = std::fs::read_dir(root.join(CMDS)).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".md").map(String::from)).collect();
    names.sort();
    for n in names {
        let first = std::fs::read_to_string(root.join(CMDS).join(format!("{n}.md"))).unwrap_or_default();
        eprintln!("/{n}  {}", first.lines().next().unwrap_or("").chars().take(70).collect::<String>());
    }
}

fn turn_json(kind: &str, t: zorvik::meter::Turn) -> serde_json::Value {
    json!({"type": kind, "prompt": t.prompt, "cached": t.cached, "generated": t.generated, "tok_s": t.gen_tps, "secs": t.secs})
}

fn stats(a: &Agent) {
    eprintln!("session: {} model calls | {} | tool calls {} | malformed {}", a.session.turns.len(), a.session.total(), a.calls, a.malformed);
}

fn summary(args: &serde_json::Value) -> String {
    let s = args.get("command").or(args.get("path")).or(args.get("pattern")).map_or(args.to_string(), |v| v.as_str().unwrap_or("").to_string());
    s.lines().next().unwrap_or("").chars().take(160).collect()
}
