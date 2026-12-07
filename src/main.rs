use serde_json::json;
use std::io::{BufRead, Write};
use zorvik::agent::{Agent, Event};
use zorvik::{chat::{Client, Delta}, config, meter::Session, server};

// Stable prefix: never changes mid-session so the server reuses its KV cache. Dynamic text goes last.
const SYSTEM: &str = "You are Zorvik, a coding agent working in the project at {root}. Be terse: no preamble, no restating the task, no closing summary. Code and errors stay complete. \
Use tools to inspect and change code: grep/glob to find, read with line ranges, edit with small search/replace blocks (never rewrite a whole file for a small change), bash to build and run tests. \
Verify fixes by running the tests. Paths are relative to the project root.";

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
    let client = Client { url: srv.url.clone(), api_key: cfg.api_key.clone(), model: srv.model.clone(), slot: None };
    let mut agent = Agent {
        client: &client,
        cfg: &cfg,
        root: &root,
        msgs: vec![json!({"role": "system", "content": SYSTEM.replace("{root}", &root.display().to_string())})],
        session: Session::default(),
        malformed: 0,
        calls: 0,
    };
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = std::io::stdout();
    eprintln!("permissions: {}", cfg.mode);
    eprint!("> ");
    while let Some(line) = lines.next() {
        let line = line.map_err(|e| e.to_string())?;
        match line.trim() {
            "" => {}
            "/exit" | "/quit" => break,
            "/stats" => stats(&agent),
            input => {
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
                    Event::Result(r) => eprintln!("\x1b[2m  {}\x1b[0m", r.lines().next().unwrap_or("").chars().take(160).collect::<String>()),
                    Event::Step(t) => eprintln!("\x1b[2m[{t}]\x1b[0m"),
                };
                let mut ask = |why: &str| {
                    eprint!("\x1b[33mallow {why}? [y/N] \x1b[0m");
                    matches!(lines.next(), Some(Ok(a)) if a.trim().eq_ignore_ascii_case("y"))
                };
                if let Err(e) = agent.turn(input, &mut ask, &mut on) {
                    eprintln!("\nerror: {e}");
                }
            }
        }
        eprint!("> ");
    }
    stats(&agent);
    Ok(())
}

fn stats(a: &Agent) {
    eprintln!("session: {} model calls | {} | tool calls {} | malformed {}", a.session.turns.len(), a.session.total(), a.calls, a.malformed);
}

fn summary(args: &serde_json::Value) -> String {
    let s = args.get("command").or(args.get("path")).or(args.get("pattern")).map_or(args.to_string(), |v| v.as_str().unwrap_or("").to_string());
    s.lines().next().unwrap_or("").chars().take(160).collect()
}
