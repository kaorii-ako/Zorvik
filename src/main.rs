use serde_json::json;
use std::io::{BufRead, Write};
use zorvik::{chat::{Client, Delta}, config, meter::Session, server};

// Stable prefix: never changes mid-session so the server reuses its KV cache. Dynamic text goes last.
const SYSTEM: &str = "You are Zorvik, a coding assistant. Be terse: no preamble, no restating the task, no closing summary. Code and errors stay complete.";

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
    let mut msgs = vec![json!({"role": "system", "content": SYSTEM})];
    let mut session = Session::default();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    eprint!("> ");
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        match line.trim() {
            "" => {}
            "/exit" | "/quit" => break,
            "/stats" => eprintln!("session: {} turns | {}", session.turns.len(), session.total()),
            input => {
                msgs.push(json!({"role": "user", "content": input}));
                let mut dim = false;
                let res = client.stream(&msgs, |d| {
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
                });
                match res {
                    Ok((text, turn)) => {
                        msgs.push(json!({"role": "assistant", "content": text}));
                        session.turns.push(turn);
                        eprintln!("\n\x1b[2m[{turn}]\x1b[0m");
                    }
                    Err(e) => {
                        msgs.pop();
                        eprintln!("\nerror: {e}");
                    }
                }
            }
        }
        eprint!("> ");
    }
    eprintln!("\nsession: {} turns | {}", session.turns.len(), session.total());
    Ok(())
}
