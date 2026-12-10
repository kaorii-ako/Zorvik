use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};

mod onboard;
mod tui;
use zorvik::agent::{Agent, Event, plan_steps};
use zorvik::checkpoint::Checkpoints;
use zorvik::{
    chat::{Client, Delta},
    config,
    meter::Session,
    server,
};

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
    // Restore the terminal and leave a crash report if we panic.
    std::panic::set_hook(Box::new(|info| {
        ratatui::restore();
        let dir = zorvik::config::cache_dir();
        let _ = std::fs::create_dir_all(&dir);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("crash-{ts}.log"));
        let _ = std::fs::write(&path, format!("{info}\n"));
        eprintln!(
            "Zorvik crashed. Report: {} . run `zorvik doctor --json`",
            path.display()
        );
    }));
    if let Err(e) = run() {
        eprintln!("zorvik: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("zorvik {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // TLS: use ring (pure Rust) so static musl builds don't need aws-lc/glibc __isoc23 symbols.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let global = config::config_dir().join("config.toml");
    let setup_flag = std::env::args().any(|a| a == "--setup" || a == "setup");
    let first_run = !global.exists() && !root.join(".zorvik/config.toml").exists();
    let did_setup = (setup_flag || first_run) && std::io::stdin().is_terminal();
    if did_setup {
        onboard::run(&global)?;
        if setup_flag {
            return Ok(());
        }
    } else if first_run {
        eprintln!(
            "no config yet; run `zorvik --setup` or create {} with:\n  url = \"http://127.0.0.1:8080\"\n  model = \"<model name, or GGUF path for llama.cpp>\"",
            global.display()
        );
    }
    let cfg = config::load(&root)?;
    let srv = server::start(&cfg)?;
    for l in &srv.report {
        eprintln!("{l}");
    }
    if let Some(task) = flag("--swarm") {
        let o = swarm(&cfg, &root, &srv, &task, &|s| {
            eprintln!("\x1b[2m{s}\x1b[0m")
        });
        println!("{}\nfiles: {}", o.text.trim(), o.files.join(", "));
        return if o.ok {
            Ok(())
        } else {
            Err("swarm failed".into())
        };
    }
    let client = Client {
        url: srv.url.clone(),
        api_key: cfg.api_key.clone(),
        model: srv.model.clone(),
        slot: None,
    };
    let skills = zorvik::skills::scan(&root, cfg.claude_import);
    let mcp = zorvik::mcp::Mcp::connect(&root, cfg.claude_import);
    for e in mcp.iter().flat_map(|m| &m.errors) {
        eprintln!("WARN: {e}");
    }
    let extra =
        zorvik::skills::index(&skills) + &mcp.as_ref().map(|m| m.index()).unwrap_or_default();
    let mut agent = Agent {
        client: &client,
        cfg: &cfg,
        root: &root,
        msgs: vec![json!({"role": "system", "content": system(&root, &extra)})],
        session: Session::default(),
        malformed: 0,
        calls: 0,
        ckpt: Checkpoints::new(&root)
            .map_err(|e| eprintln!("undo disabled: {e}"))
            .ok(),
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
    let r = if std::env::args().any(|a| a == "--plain") || !std::io::stdout().is_terminal() {
        let mut ui = Plain {
            lines: std::io::stdin().lock().lines(),
            dim: false,
            wrote: false,
        };
        eprintln!("permissions: {} | /help", cfg.mode);
        loop {
            eprint!("{}> ", agent.ckpt.as_ref().map_or(0, |c| c.n) + 1);
            let Some(line) = ui.lines.next() else {
                break Ok(());
            };
            match line {
                Err(e) => break Err(e.to_string()),
                Ok(line) if !command(&mut agent, &srv, &line, &mut ui) => break Ok(()),
                Ok(_) if std::mem::take(&mut ui.wrote) => println!("\x1b[0m"),
                Ok(_) => {}
            }
        }
    } else {
        unsafe {
            std::env::set_var("ZORVIK_TUI", "1");
        }
        tui::run(&mut agent, &srv)
    };
    eprintln!("{}", stats(&agent));
    hook("session_end", &cfg.hooks.session_end);
    r
}

/// What a frontend (line REPL or TUI) provides to the shared command dispatch.
trait Ui {
    fn event(&mut self, e: Event);
    /// Permission ask: true = run the call.
    fn ask(&mut self, why: &str) -> bool;
    /// Harness output (also used as the swarm log, which runs on several threads).
    fn log(&self) -> &(dyn Fn(&str) + Sync);
    /// Plan approval: the steps to run, or None to cancel.
    fn approve(&mut self, steps: Vec<String>) -> Option<Vec<String>>;
    /// Plan task list, `cur` = step running now; empty = hide.
    fn tasks(&mut self, steps: &[String], cur: usize);
}

/// One input line from either frontend. false = exit.
fn command(agent: &mut Agent, srv: &server::Server, line: &str, ui: &mut dyn Ui) -> bool {
    let root = agent.root;
    match line.trim() {
        "" => {}
        "/exit" | "/quit" => return false,
        "/stats" | "/cost" => ui.log()(&stats(agent)),
        "/status" => ui.log()(&status(agent, srv)),
        l if l == "/theme" || l.starts_with("/theme ") => {
            let v = l.strip_prefix("/theme").unwrap_or("").trim();
            if v.is_empty() {
                ui.log()(&format!("theme: {}", agent.cfg.theme));
            } else if ["auto", "dark", "light", "mono"].contains(&v) {
                ui.log()(&format!(
                    "theme {v}: set `theme = \"{v}\"` in config.toml to persist (applies on next run)"
                ));
            } else {
                ui.log()("usage: /theme auto|dark|light|mono");
            }
        }
        "/model" => ui.log()(&model_info(agent, srv)),
        "/help" => ui.log()(&help(root)),
        "/setup" => {
            if std::env::var_os("ZORVIK_TUI").is_some() {
                ui.log()("onboarding needs a plain terminal: exit and run `zorvik --setup`")
            } else {
                match onboard::run(&config::config_dir().join("config.toml")) {
                    Ok(()) => ui.log()("setup complete; restart zorvik to use the new config"),
                    Err(e) => ui.log()(&format!("setup error: {e}")),
                }
            }
        }
        l if l == "/models" || l.starts_with("/models ") => {
            let q = l.strip_prefix("/models").unwrap_or("").trim();
            if q.is_empty() {
                ui.log()("usage: /models <search query>");
            } else {
                match onboard::search(q) {
                    Ok(rs) if rs.is_empty() => ui.log()("no results"),
                    Ok(rs) => {
                        let mut s = String::new();
                        for (i, (id, dl)) in rs.iter().enumerate() {
                            s += &format!("{}. {}  ({} downloads)\n", i + 1, id, dl);
                        }
                        ui.log()(&s);
                    }
                    Err(e) => ui.log()(&format!("search failed: {e}")),
                }
            }
        }
        "/clear" => {
            agent.msgs.truncate(1);
            ui.log()("conversation cleared (undo history kept)");
        }
        "/compact" => {
            let task = agent
                .msgs
                .iter()
                .rev()
                .find(|m| m["role"] == "user")
                .and_then(|m| m["content"].as_str())
                .unwrap_or("")
                .to_string();
            let n = agent.msgs.len();
            match agent.compact(&task, &zorvik::tools::schemas(), &mut |_| {}) {
                Ok(()) if agent.msgs.len() < n => {
                    ui.log()(&format!("compacted {n} -> {} messages", agent.msgs.len()))
                }
                Ok(()) => ui.log()("nothing to compact"),
                Err(e) => ui.log()(&format!("error: {e}")),
            }
        }
        l if l == "/map" || l.starts_with("/map ") => ui.log()(&zorvik::repomap::map(
            root,
            &l[4..],
            agent.cfg.map_tokens.max(1),
        )),
        l if l == "/undo" || l.starts_with("/undo ") => ui.log()(&undo(agent, l[5..].trim())),
        l if l.starts_with("/plan ") => plan(agent, l[6..].trim(), ui),
        l if l.starts_with("/swarm ") => {
            let o = swarm(agent.cfg, root, srv, l[7..].trim(), ui.log());
            ui.log()(&format!("{}\nfiles: {}", o.text.trim(), o.files.join(", ")));
            // The parent gets the summary + paths only, never the subagents' transcripts.
            agent.msgs.push(json!({"role": "user", "content": format!("(Subagents did: {l}\nResult: {}\nFiles: {})", o.text.trim(), o.files.join(", "))}));
        }
        input => match custom(root, input) {
            Some(p) => drop(turn(agent, &p, ui)),
            // "/word" that isn't a command: likely a typo, don't send it. "/some/path ..." goes to the model.
            None if input.starts_with('/')
                && !input.split(' ').next().unwrap_or("")[1..].contains('/') =>
            {
                ui.log()(&format!("unknown command {input}, see /help"))
            }
            None => drop(turn(agent, input, ui)),
        },
    }
    true
}

/// planner -> steps -> reviewer on one model, one slot per role. Restores saved slot states first (resume),
/// saves them after. Prints per-slot cache hits.
fn swarm(
    cfg: &config::Config,
    root: &std::path::Path,
    srv: &server::Server,
    task: &str,
    log: &(dyn Fn(&str) + Sync),
) -> zorvik::swarm::Outcome {
    use zorvik::swarm::{ROLES, Swarm};
    let sw = Swarm {
        cfg,
        root,
        url: srv.url.clone(),
        model: srv.model.clone(),
        api_key: cfg.api_key.clone(),
        ctx: srv.ctx,
        system: system(root, ""),
        slots: (0..srv.slots).map(|_| Default::default()).collect(),
        log,
    };
    let restored = sw.restore();
    let o = sw.run(task);
    sw.save();
    for (i, m) in sw.slots.iter().enumerate() {
        let s = m.lock().unwrap();
        let roles: Vec<&str> = ROLES
            .iter()
            .enumerate()
            .filter(|(r, _)| r % srv.slots == i)
            .map(|(_, r)| r.0)
            .collect();
        let first = s.turns.first().map_or(0.0, |t| t.hit_pct());
        let restored = restored[i].map_or("none".into(), |n| format!("{n} tokens"));
        log(&format!(
            "slot {i} ({}): {} calls, hit {:.0}% (first call {first:.0}%), restored {restored} | {}",
            roles.join("/"),
            s.turns.len(),
            s.total().hit_pct(),
            s.total()
        ));
    }
    o
}

type Lines = std::io::Lines<std::io::StdinLock<'static>>;

/// Line REPL: streams to stdout, harness lines to stderr, asks y/N on stdin.
struct Plain {
    lines: Lines,
    dim: bool,
    /// Model text was written this command (reset colour + newline after it).
    wrote: bool,
}

impl Ui for Plain {
    fn event(&mut self, e: Event) {
        let mut out = std::io::stdout();
        match e {
            Event::Delta(d) => {
                let (s, r) = match d {
                    Delta::Text(s) => (s, false),
                    Delta::Reasoning(s) => (s, true),
                };
                if r != self.dim {
                    self.dim = r;
                    let _ = write!(out, "{}", if r { "\x1b[2m" } else { "\x1b[0m\n" });
                }
                self.wrote = true;
                let _ = write!(out, "{s}");
                let _ = out.flush();
            }
            Event::Call(name, args) => {
                eprintln!("\x1b[0m\n\x1b[36m● {name}\x1b[0m {}", summary(args))
            }
            Event::Result(r, _) => eprintln!(
                "\x1b[2m  {}\x1b[0m",
                r.lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(160)
                    .collect::<String>()
            ),
            Event::Step(t) => eprintln!("\x1b[2m[{t}]\x1b[0m"),
            Event::Note(n) => eprintln!("\x1b[2m-- {n}\x1b[0m"),
        }
    }
    fn ask(&mut self, why: &str) -> bool {
        eprint!("\x1b[33mallow {why}? [y/N] \x1b[0m");
        matches!(self.lines.next(), Some(Ok(a)) if a.trim().eq_ignore_ascii_case("y"))
    }
    fn log(&self) -> &(dyn Fn(&str) + Sync) {
        &|s| eprintln!("\x1b[2m{s}\x1b[0m")
    }
    fn approve(&mut self, mut steps: Vec<String>) -> Option<Vec<String>> {
        loop {
            self.tasks(&steps, 0);
            eprint!("run this plan? [y]es / [e]dit / [N]o ");
            match self.lines.next() {
                Some(Ok(a)) if a.trim().eq_ignore_ascii_case("y") => return Some(steps),
                Some(Ok(a)) if a.trim().eq_ignore_ascii_case("e") => steps = edit(&steps),
                _ => return None,
            }
        }
    }
    fn tasks(&mut self, steps: &[String], cur: usize) {
        for (i, s) in steps.iter().enumerate() {
            let m = if i < cur {
                "\x1b[32m[x]"
            } else if i == cur {
                "\x1b[33m[>]"
            } else {
                "[ ]"
            };
            eprintln!("{m} {}. {s}\x1b[0m", i + 1);
        }
    }
}

/// One agent turn through the frontend. Returns the final reply.
fn turn(agent: &mut Agent, input: &str, ui: &mut dyn Ui) -> Option<String> {
    let ui = std::cell::RefCell::new(ui);
    let r = agent.turn(input, &mut |why| ui.borrow_mut().ask(why), &mut |e| {
        ui.borrow_mut().event(e)
    });
    r.map_err(|e| ui.borrow().log()(&format!("error: {e}")))
        .ok()
}

fn undo(agent: &mut Agent, arg: &str) -> String {
    let Some(c) = &mut agent.ckpt else {
        return "undo unavailable: git not found".into();
    };
    let n = match arg {
        "" => None,
        a => match a.parse() {
            Ok(n) => Some(n),
            Err(_) => return "usage: /undo [turn number]".into(),
        },
    };
    match c.undo(n) {
        Ok(n) => {
            // Tell the model, or it will assume its edits are still there.
            agent.msgs.push(json!({"role": "user", "content": format!("(I reverted all file changes you made in turn {n}.)")}));
            format!("reverted file changes of turn {n}")
        }
        Err(e) => e,
    }
}

/// Plan mode: read-only turn that returns numbered steps; user approves or edits; then one turn per step.
fn plan(agent: &mut Agent, task: &str, ui: &mut dyn Ui) {
    agent.plan_only = true;
    let text = turn(
        agent,
        &format!(
            "PLAN MODE. Inspect with read-only tools if needed, then reply with only a numbered list of concrete steps, one line each. Change nothing yet.\nTask: {task}"
        ),
        ui,
    );
    agent.plan_only = false;
    let steps = text.map(|t| plan_steps(&t)).unwrap_or_default();
    if steps.is_empty() {
        return ui.log()("no plan steps");
    }
    let Some(steps) = ui.approve(steps) else {
        return ui.tasks(&[], 0);
    };
    for i in 0..steps.len() {
        ui.tasks(&steps, i);
        if turn(
            agent,
            &format!(
                "Do step {} of the plan: {}\nOnly this step; stop when it is done.",
                i + 1,
                steps[i]
            ),
            ui,
        )
        .is_none()
        {
            ui.tasks(&[], 0);
            return ui.log()(&format!("plan stopped at step {}", i + 1));
        }
    }
    ui.tasks(&steps, steps.len());
}

/// Open the plan in $VISUAL/$EDITOR (default vi); empty or failed edit keeps the old plan.
fn edit(steps: &[String]) -> Vec<String> {
    let p = config::cache_dir().join("plan.md");
    let text: String = steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}\n", i + 1))
        .collect();
    let ed = std::env::var("VISUAL")
        .or(std::env::var("EDITOR"))
        .unwrap_or("vi".into());
    let ok = std::fs::create_dir_all(config::cache_dir()).is_ok()
        && std::fs::write(&p, text).is_ok()
        && std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{ed} \"$1\""))
            .arg("sh")
            .arg(&p)
            .status()
            .is_ok_and(|s| s.success());
    let new = if ok {
        plan_steps(&std::fs::read_to_string(&p).unwrap_or_default())
    } else {
        vec![]
    };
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
        Event::Result(r, d) => {
            emit(json!({"type": "tool_result", "output": r, "harness_us": d.as_micros() as u64}))
        }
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
    let (name, args) = line
        .strip_prefix('/')?
        .split_once(' ')
        .unwrap_or((&line[1..], ""));
    if name.is_empty() || name.contains(['/', '\\', '.']) {
        return None;
    }
    let body = std::fs::read_to_string(root.join(CMDS).join(format!("{name}.md"))).ok()?;
    let args = args.trim();
    Some(
        if body.contains("$ARGUMENTS") {
            body.replace("$ARGUMENTS", args)
        } else {
            format!("{}\n\n{args}", body.trim_end())
        }
        .trim()
        .to_string(),
    )
}

fn help(root: &std::path::Path) -> String {
    let mut s = String::from(
        "/setup  interactive model/backend setup\n/models <q>  search HuggingFace GGUF models\n/plan <task>  plan read-only, approve, run step by step\n/swarm <task>  planner/coder/reviewer subagents\n\
/undo [turn]  revert a turn's file changes\n/map [task]  print the repo map\n/compact  summarize old turns into the ledger\n\
/clear  drop the conversation\n/cost  token usage (also /stats)\n/status  full status + config\n/model  show model/backend info\n/theme [name]  set theme (auto|dark|light|mono)\n/help  this list\n/exit  quit",
    );
    let mut names: Vec<String> = std::fs::read_dir(root.join(CMDS))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".md")
                .map(String::from)
        })
        .collect();
    names.sort();
    for n in names {
        let first =
            std::fs::read_to_string(root.join(CMDS).join(format!("{n}.md"))).unwrap_or_default();
        s += &format!(
            "\n/{n}  {}",
            first
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(70)
                .collect::<String>()
        );
    }
    s
}

fn turn_json(kind: &str, t: zorvik::meter::Turn) -> serde_json::Value {
    json!({"type": kind, "prompt": t.prompt, "cached": t.cached, "generated": t.generated, "tok_s": t.gen_tps, "secs": t.secs})
}

fn stats(a: &Agent) -> String {
    format!(
        "session: {} model calls | {} | tool calls {} | malformed {}",
        a.session.turns.len(),
        a.session.total(),
        a.calls,
        a.malformed
    )
}

fn status(a: &Agent, srv: &zorvik::server::Server) -> String {
    format!(
        "model: {}\nbackend: {}\nurl: {}\nctx: {}\nmode: {}\ntheme: {}\n{}",
        srv.model,
        a.cfg.backend,
        srv.url,
        srv.ctx,
        a.cfg.mode,
        a.cfg.theme,
        stats(a)
    )
}

fn model_info(a: &Agent, srv: &zorvik::server::Server) -> String {
    format!(
        "model: {}\nbackend: {}\nurl: {}\nctx: {}\nkv_type: {}\nmode: {}",
        srv.model, a.cfg.backend, srv.url, srv.ctx, a.cfg.kv_type, a.cfg.mode
    )
}

fn summary(args: &serde_json::Value) -> String {
    let s = args
        .get("command")
        .or(args.get("path"))
        .or(args.get("pattern"))
        .map_or(args.to_string(), |v| v.as_str().unwrap_or("").to_string());
    s.lines().next().unwrap_or("").chars().take(160).collect()
}
