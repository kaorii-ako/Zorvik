use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};

mod doctor;
mod llama_install;
mod onboard;
mod tui;
mod update;
mod wizard;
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
        tui::term_off();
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
    // TLS: use ring (pure Rust) so static musl builds don't need aws-lc/glibc __isoc23 symbols.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Err(e) = run() {
        if e == "cancelled" {
            // Ctrl-C at the startup screen: the .part file stays for resume.
            zorvik::style::hint("cancelled; a partial download resumes next run");
            std::process::exit(0);
        }
        if e.contains('→') {
            eprintln!("{e}");
        } else {
            zorvik::style::print_error("zorvik", &e, &["zorvik doctor", "zorvik --help"]);
        }
        std::process::exit(1);
    }
}

/// Parsed command line. Unknown flags/commands are rejected with exit code 2 (SHIP_PLAN P0).
#[derive(Debug, PartialEq)]
enum Cmd {
    Run,
    Setup(SetupArgs),
    Doctor { json: bool },
    Update,
    Models(Option<String>),
    Version,
    Help,
    TuiDemo,
}

/// `zorvik setup` options. `--yes` is the non-interactive path (docs/CI).
#[derive(Debug, Default, PartialEq)]
struct SetupArgs {
    install_llama: bool,
    cpu: bool,
    yes: bool,
    backend: Option<String>,
    url: Option<String>,
    model: Option<String>,
    mode: Option<String>,
}

#[derive(Debug)]
struct Args {
    cmd: Cmd,
    /// `-p <task>`: headless one-shot.
    task: Option<String>,
    /// `--swarm <task>`
    swarm: Option<String>,
    plain: bool,
}

const USAGE: &str = "zorvik {version}: terminal coding agent for local and remote models

USAGE
  zorvik [options]              start in this directory
  zorvik -p \"<task>\"            run one task and print the result
  zorvik <command>

COMMANDS
  setup       choose a backend and model
  setup --install-llama [--cpu]   download a prebuilt llama.cpp
  setup --yes --backend ollama --url <url> --model <name> [--mode reads]
  doctor      check your install and tell you how to fix problems
  models      search Hugging Face for GGUF models
  update      install the latest release

OPTIONS
  --plain     no TUI, line-by-line output
  --swarm     run planner, coder and reviewer subagents
  -V, --version   -h, --help
";

fn usage() -> String {
    USAGE.replace("{version}", env!("CARGO_PKG_VERSION"))
}

const KNOWN: &[&str] = &[
    "--help",
    "-h",
    "--version",
    "-V",
    "--setup",
    "--yes",
    "-y",
    "--install-llama",
    "--cpu",
    "--backend",
    "--url",
    "--model",
    "--mode",
    "--plain",
    "--tui-demo",
    "-p",
    "--swarm",
    "setup",
    "doctor",
    "update",
    "models",
    "version",
    "--json",
];

/// Edit distance, capped: anything over `max` counts as `max + 1`.
fn edit_distance(a: &str, b: &str, max: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()].min(max + 1)
}

/// Best known-token suggestion for a typo, if one is close enough.
fn did_you_mean(input: &str) -> Option<&'static str> {
    let bare = input.trim_start_matches('-');
    let want_flag = input.starts_with('-');
    let mut best: Option<(usize, &'static str)> = None;
    for k in KNOWN {
        // Bare words suggest subcommands only; flags suggest flags.
        if want_flag != k.starts_with('-') {
            continue;
        }
        let d = edit_distance(bare, k.trim_start_matches('-'), 3);
        if d <= (bare.len() / 3).max(2) && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, k));
        }
    }
    best.map(|(_, k)| k)
}

/// Parse argv. Prints a §3-formatted usage error and exits with code 2 on bad input.
fn parse_args() -> Args {
    match parse(std::env::args().skip(1).collect()) {
        Ok(a) => a,
        Err(msg) => usage_error(&msg),
    }
}

/// Pure parser: `Err(msg)` is a usage error (caller exits 2 with a §3 message).
fn parse(argv: Vec<String>) -> Result<Args, String> {
    let mut a = Args {
        cmd: Cmd::Run,
        task: None,
        swarm: None,
        plain: false,
    };
    let mut i = 0;
    let mut cmd_seen = false;
    while i < argv.len() {
        let arg = argv[i].clone();
        // After a subcommand, everything is that command's own args.
        if cmd_seen {
            match (&mut a.cmd, arg.as_str()) {
                (_, "-h" | "--help") => a.cmd = Cmd::Help,
                (Cmd::Doctor { json }, "--json") => *json = true,
                (Cmd::Setup(o), "--install-llama") => o.install_llama = true,
                (Cmd::Setup(o), "--cpu") => o.cpu = true,
                (Cmd::Setup(o), "--yes" | "-y") => o.yes = true,
                (Cmd::Setup(o), flag)
                    if matches!(flag, "--backend" | "--url" | "--model" | "--mode") =>
                {
                    let v = argv.get(i + 1).cloned();
                    let Some(v) = v.filter(|v| !v.starts_with('-')) else {
                        return Err(format!("`{flag}` needs a value"));
                    };
                    match flag {
                        "--backend" => o.backend = Some(v),
                        "--url" => o.url = Some(v),
                        "--model" => o.model = Some(v),
                        _ => o.mode = Some(v),
                    }
                    i += 1;
                }
                (Cmd::Models(q), other) if !other.starts_with('-') => match q {
                    None => *q = Some(other.to_string()),
                    Some(_) => return Err(format!("unexpected argument `{arg}`")),
                },
                _ => return Err(format!("unexpected argument `{arg}`")),
            }
            i += 1;
            continue;
        }
        match arg.as_str() {
            "-h" | "--help" => a.cmd = Cmd::Help,
            "-V" | "--version" | "version" => a.cmd = Cmd::Version,
            "--setup" | "setup" => a.cmd = Cmd::Setup(SetupArgs::default()),
            "doctor" => a.cmd = Cmd::Doctor { json: false },
            "update" => a.cmd = Cmd::Update,
            "models" => a.cmd = Cmd::Models(None),
            "--tui-demo" => a.cmd = Cmd::TuiDemo,
            "--plain" => {
                a.plain = true;
                i += 1;
                continue;
            }
            "-p" | "--swarm" => {
                let v = argv.get(i + 1).cloned();
                let Some(v) = v.filter(|v| !v.starts_with('-')) else {
                    return Err(format!("`{arg}` needs a value"));
                };
                if arg == "-p" {
                    a.task = Some(v);
                } else {
                    a.swarm = Some(v);
                }
                i += 2;
                continue;
            }
            other if other.starts_with('-') => {
                return Err(match did_you_mean(other) {
                    Some(s) => format!("unknown flag `{other}`; did you mean `{s}`?"),
                    None => format!("unknown flag `{other}`"),
                });
            }
            other => {
                return Err(match did_you_mean(other) {
                    Some(s) => format!("unknown command `{other}`; did you mean `zorvik {s}`?"),
                    None => format!("unknown command `{other}`"),
                });
            }
        }
        cmd_seen = matches!(
            arg.as_str(),
            "--setup"
                | "setup"
                | "doctor"
                | "update"
                | "models"
                | "version"
                | "-V"
                | "--version"
                | "-h"
                | "--help"
        );
        i += 1;
    }
    Ok(a)
}

#[cold]
fn usage_error(msg: &str) -> ! {
    zorvik::style::print_error(
        msg,
        "zorvik did not start because of the command line above.",
        &["zorvik --help"],
    );
    std::process::exit(2);
}

/// `zorvik models <query>`: Hugging Face GGUF search outside the TUI.
fn models_cmd(query: Option<String>) -> Result<(), String> {
    let Some(q) = query.filter(|q| !q.trim().is_empty()) else {
        zorvik::style::print_error(
            "zorvik models",
            "give a search query, e.g. `zorvik models qwen3 gguf`.",
            &["zorvik models <query>"],
        );
        return Ok(());
    };
    match onboard::search(&q) {
        Ok(rs) if rs.is_empty() => {
            println!("no GGUF models found for \"{q}\"");
            Ok(())
        }
        Ok(rs) => {
            println!(
                "{}",
                zorvik::style::heading(&format!("{n} results for \"{q}\"", n = rs.len()))
            );
            for (id, dl) in &rs {
                println!("{:>10} downloads  {}", fmt_dl(*dl), id);
            }
            println!(
                "\npick one and run `zorvik setup` to configure it, or `/models {q}` inside zorvik."
            );
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn fmt_dl(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn run() -> Result<(), String> {
    let args = parse_args();
    match args.cmd {
        Cmd::TuiDemo => return tui::demo::run(),
        Cmd::Help => {
            print!("{}", usage());
            return Ok(());
        }
        Cmd::Version => {
            println!("zorvik {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Cmd::Setup(o) => {
            if o.install_llama {
                let force = if o.cpu {
                    Some(llama_install::Hw::Cpu)
                } else {
                    None
                };
                match llama_install::install(false, force) {
                    Ok(bin) => {
                        println!(
                            "{}",
                            zorvik::style::ok(&format!("llama-server ready: {}", bin.display()))
                        );
                        return Ok(());
                    }
                    Err(e) => {
                        zorvik::style::print_error(
                            "llama.cpp install failed",
                            &e,
                            &[
                                "build from source: https://github.com/ggml-org/llama.cpp/blob/master/docs/build.md",
                                "or use Ollama: https://ollama.com",
                            ],
                        );
                        return Ok(());
                    }
                }
            }
            let global = config::config_dir().join("config.toml");
            if o.yes {
                let mode = o.mode.clone().unwrap_or_else(|| "reads".into());
                wizard::run_yes(
                    &wizard::Yes {
                        backend: o.backend.clone().unwrap_or_else(|| "llamacpp".into()),
                        url: o.url.clone(),
                        model: o.model.clone(),
                        mode,
                    },
                    &global,
                )?;
            } else {
                wizard::run_interactive(&global)?;
            }
            return Ok(());
        }
        Cmd::Models(q) => return models_cmd(q),
        Cmd::Doctor { json } => {
            let report = doctor::collect();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
                std::process::exit(i32::from(report.problems > 0));
            } else {
                std::process::exit(doctor::print(&report));
            }
        }
        Cmd::Update => {
            update::run()?;
            return Ok(());
        }
        Cmd::Run => {}
    }
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let global = config::config_dir().join("config.toml");
    let first_run = !global.exists() && !root.join(".zorvik/config.toml").exists();
    if first_run && std::io::stdin().is_terminal() {
        wizard::run_interactive(&global)?;
    } else if first_run {
        zorvik::style::print_error(
            "no config yet",
            &format!(
                "zorvik needs a backend to talk to. Create {} with:\n     url = \"http://127.0.0.1:8080\"\n     model = \"<model name, or GGUF path for llama.cpp>\"",
                global.display()
            ),
            &["zorvik setup", "zorvik doctor"],
        );
    }
    let cfg = config::load(&root)?;
    zorvik::tools::set_limits(cfg.tool_max_lines, cfg.tool_max_bytes);
    // The startup screen (download + load, visible) needs a terminal and the
    // full TUI; every other path keeps the plain stderr progress.
    let interactive = !args.plain
        && args.task.is_none()
        && args.swarm.is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal();
    let srv = if interactive {
        tui::boot(&cfg, &root.display().to_string())?
    } else {
        server::start(&cfg)?
    };
    for l in &srv.report {
        eprintln!("{l}");
    }
    if let Some(task) = args.swarm {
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
        api_key: zorvik::config::resolve_api_key(&cfg),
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
        mode_override: None,
        ctx: srv.ctx,
        skills,
        mcp,
        map_sig: None,
        id: "main".into(),
    };
    let hook = |event: &str, cmds: &[String]| {
        if let Err(e) = zorvik::tools::hooks(&root, cmds, &json!({"event": event})) {
            eprintln!("WARN: {e}");
        }
    };
    hook("session_start", &cfg.hooks.session_start);
    if let Some(task) = args.task {
        let r = headless(&mut agent, &custom(&root, &task).unwrap_or(task));
        hook("session_end", &cfg.hooks.session_end);
        return r;
    }
    let r = if args.plain || !std::io::stdout().is_terminal() {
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
    fn turn_start(&mut self, _n: usize) {}
    fn turn_end(&mut self, _n: usize, _edited: bool) {}
    fn undone(&mut self, _n: usize) {}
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
        "/doctor" => ui.log()(&doctor_note(&doctor::collect())),
        l if l == "/mode" || l.starts_with("/mode ") => {
            let v = l[5..].trim();
            if v.is_empty() {
                ui.log()(&format!(
                    "mode: {}",
                    agent.mode_override.as_deref().unwrap_or(&agent.cfg.mode)
                ));
            } else {
                match wizard::valid_mode(v) {
                    Ok(m) => {
                        ui.log()(&format!("mode {m} for this session"));
                        agent.mode_override = Some(m);
                    }
                    Err(_) => ui.log()("usage: /mode ask|reads|auto"),
                }
            }
        }
        "/help" => ui.log()(&help(root)),
        "/setup" => {
            if std::env::var_os("ZORVIK_TUI").is_some() {
                ui.log()("onboarding needs a plain terminal: exit and run `zorvik setup`")
            } else {
                match wizard::run_interactive(&config::config_dir().join("config.toml")) {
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
        l if l == "/undo" || l.starts_with("/undo ") => {
            let r = undo(agent, l[5..].trim());
            if let Some(n) = r
                .strip_prefix("reverted file changes of turn ")
                .and_then(|n| n.parse().ok())
            {
                ui.undone(n);
            }
            ui.log()(&r)
        }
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
            None => {
                if agent.session.turns.is_empty() {
                    if agent.cfg.mode == "auto" && agent.mode_override.is_none() {
                        ui.log()("auto runs commands without asking. /mode reads to change.");
                    }
                    if new_project(root) {
                        ui.log()(
                            "new project — try /plan <task> to plan read-only before writing code.",
                        );
                    }
                }
                drop(turn(agent, input, ui))
            }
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
        api_key: zorvik::config::resolve_api_key(cfg),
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
static LOCAL_TURNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn turn(agent: &mut Agent, input: &str, ui: &mut dyn Ui) -> Option<String> {
    let n = match &agent.ckpt {
        Some(c) => c.n + 1,
        None => LOCAL_TURNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
    };
    ui.turn_start(n);
    let r = {
        let ui = std::cell::RefCell::new(&mut *ui);
        let r = agent.turn(input, &mut |why| ui.borrow_mut().ask(why), &mut |e| {
            ui.borrow_mut().event(e)
        });
        r.map_err(|e| ui.borrow().log()(&friendly_error(&e))).ok()
    };
    let edited = agent
        .ckpt
        .as_ref()
        .is_some_and(|c| c.turns.last().is_some_and(|t| t.0 == n));
    ui.turn_end(n, edited);
    r
}

fn new_project(root: &std::path::Path) -> bool {
    !std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn doctor_note(r: &doctor::Report) -> String {
    let mut s = String::new();
    for c in &r.checks {
        let mark = match c.status {
            doctor::Status::Ok => "✓",
            doctor::Status::Warn => "!",
            doctor::Status::Fail => "✗",
        };
        s += &format!("{mark} {:<13} {}\n", c.name, c.detail);
        if let Some(f) = &c.fix {
            s += &format!("    → {f}\n");
        }
    }
    s + &format!("{} problem(s), {} warning(s)", r.problems, r.warnings)
}

fn friendly_error(e: &str) -> String {
    let l = e.to_lowercase();
    let retry = "send your message again to retry";
    let (head, why, acts): (&str, String, Vec<&str>) = if l == "interrupted" {
        return "interrupted".into();
    } else if l.contains("context")
        && [
            "exceed",
            "overflow",
            "too long",
            "too large",
            "n_ctx",
            "length",
        ]
        .iter()
        .any(|k| l.contains(k))
    {
        (
            "context is full",
            "the conversation no longer fits in the model's context window.".into(),
            vec!["/compact", "/clear", "zorvik setup"],
        )
    } else if [
        "refused",
        "connect",
        "dns",
        "timed out",
        "timeout",
        "unreachable",
        "reset",
    ]
    .iter()
    .any(|k| l.contains(k))
    {
        (
            "backend not reachable",
            "zorvik could not talk to the model server.".into(),
            vec![retry, "zorvik doctor"],
        )
    } else if ["500", "502", "503", "504", "status code 5"]
        .iter()
        .any(|k| l.contains(k))
    {
        (
            "backend error",
            "the model server failed while answering.".into(),
            vec![retry, "zorvik doctor"],
        )
    } else if ["401", "403", "unauthorized", "forbidden"]
        .iter()
        .any(|k| l.contains(k))
    {
        (
            "backend refused the API key",
            "the server rejected the request as unauthorized.".into(),
            vec!["zorvik setup", "zorvik doctor"],
        )
    } else {
        let msg = e
            .find('{')
            .map_or(e, |i| &e[..i])
            .trim()
            .trim_end_matches(':');
        (
            "request failed",
            zorvik::style::truncate_mid(
                if msg.is_empty() {
                    "the backend returned an error."
                } else {
                    msg
                },
                160,
            ),
            vec![retry, "zorvik doctor"],
        )
    };
    zorvik::style::error(head, &why, &acts)
        .trim_end()
        .to_string()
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
/clear  drop the conversation\n/cost  token usage (also /stats)\n/status  full status + config\n/model  show model/backend info\n/mode [ask|reads|auto]  change safety mode for this session\n/doctor  check install and backend\n/theme [name]  set theme (auto|dark|light|mono)\n/help  this list\n/exit  quit",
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
    let l = a.session.last_turn();
    format!(
        "last turn: {} tokens ({} prompt, {} generated), cache {:.0}%\nsession: {} model calls | {} | tool calls {} | malformed {}",
        l.prompt + l.generated,
        l.prompt,
        l.generated,
        l.hit_pct(),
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

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn subcommand_help() {
        assert_eq!(p(&["setup", "--help"]).unwrap().cmd, Cmd::Help);
        assert_eq!(p(&["doctor", "-h"]).unwrap().cmd, Cmd::Help);
    }

    #[test]
    fn defaults_to_run() {
        let a = p(&[]).unwrap();
        assert_eq!(a.cmd, Cmd::Run);
        assert!(!a.plain);
        assert_eq!(a.task, None);
    }

    #[test]
    fn help_version_setup() {
        assert_eq!(p(&["--help"]).unwrap().cmd, Cmd::Help);
        assert_eq!(p(&["-h"]).unwrap().cmd, Cmd::Help);
        assert_eq!(p(&["--version"]).unwrap().cmd, Cmd::Version);
        assert_eq!(p(&["-V"]).unwrap().cmd, Cmd::Version);
        assert_eq!(p(&["setup"]).unwrap().cmd, Cmd::Setup(SetupArgs::default()));
        assert_eq!(
            p(&["--setup"]).unwrap().cmd,
            Cmd::Setup(SetupArgs::default())
        );
        assert_eq!(
            p(&["setup", "--install-llama"]).unwrap().cmd,
            Cmd::Setup(SetupArgs {
                install_llama: true,
                ..SetupArgs::default()
            })
        );
    }

    #[test]
    fn value_flags() {
        let a = p(&["-p", "fix the bug"]).unwrap();
        assert_eq!(a.task.as_deref(), Some("fix the bug"));
        assert_eq!(a.cmd, Cmd::Run);
        let a = p(&["--swarm", "build a thing", "--plain"]).unwrap();
        assert_eq!(a.swarm.as_deref(), Some("build a thing"));
        assert!(a.plain);
        assert!(p(&["-p"]).is_err(), "-p needs a value");
    }

    #[test]
    fn subcommands() {
        assert_eq!(p(&["doctor"]).unwrap().cmd, Cmd::Doctor { json: false });
        assert_eq!(
            p(&["doctor", "--json"]).unwrap().cmd,
            Cmd::Doctor { json: true }
        );
        assert_eq!(p(&["update"]).unwrap().cmd, Cmd::Update);
        assert_eq!(p(&["models"]).unwrap().cmd, Cmd::Models(None));
        assert_eq!(
            p(&["models", "qwen3 gguf"]).unwrap().cmd,
            Cmd::Models(Some("qwen3 gguf".into()))
        );
    }

    #[test]
    fn unknown_flag_rejected_with_suggestion() {
        let e = p(&["--hepl"]).unwrap_err();
        assert!(e.contains("--hepl"), "{e}");
        assert!(e.contains("--help"), "{e}");
        assert!(p(&["--plsin"]).unwrap_err().contains("--plain"));
        assert!(p(&["--definitely-not-a-flag"]).is_err());
    }

    #[test]
    fn unknown_command_rejected_with_suggestion() {
        let e = p(&["modles"]).unwrap_err();
        assert!(e.contains("models"), "{e}");
        assert!(p(&["updte"]).unwrap_err().contains("update"));
    }

    #[test]
    fn trailing_garbage_rejected() {
        assert!(p(&["doctor", "extra"]).is_err());
        assert!(p(&["models", "a", "b"]).is_err());
    }
}

#[cfg(test)]
mod p6_tests {
    use super::*;

    #[test]
    fn friendly_errors() {
        let r = friendly_error("request: io: Connection refused (os error 111)");
        assert!(r.contains("backend not reachable") && r.contains("→ zorvik doctor"));
        let r = friendly_error(
            "server: {\"code\":400,\"message\":\"the request exceeds the available context size\"}",
        );
        assert!(r.contains("context is full") && r.contains("/compact"));
        let r = friendly_error("request: http status: 500");
        assert!(r.contains("backend error") && r.contains("retry"));
        let r = friendly_error("bad chunk: x: {\"a\":1}");
        assert!(!r.contains('{') && r.contains('→'));
        assert_eq!(friendly_error("interrupted"), "interrupted");
    }

    #[test]
    fn doctor_note_marks() {
        let r = doctor::Report {
            version: "x".into(),
            checks: vec![doctor::Check {
                name: "llama-server".into(),
                status: doctor::Status::Fail,
                detail: "not found".into(),
                fix: Some("zorvik setup --install-llama".into()),
            }],
            problems: 1,
            warnings: 0,
        };
        let s = doctor_note(&r);
        assert!(s.contains("✗ llama-server") && s.contains("→ zorvik setup --install-llama"));
    }
}
