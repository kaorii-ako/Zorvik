//! Setup wizard v2 (SHIP_PLAN P5). Fixed steps: Backend -> Model -> Safety ->
//! Review, arrow-key lists, auto-detection, and a `--yes` non-interactive path.
//!
//! Everything that can be a pure function is: validators, the TOML renderer
//! and the atomic writer are unit-tested and round-trip through `config::load`.
use std::path::Path;

// ---------- answers ----------

/// Everything the wizard collects. `render()` turns this into config TOML.
#[derive(Debug, Clone, Default)]
pub struct Answers {
    /// "llamacpp" | "ollama" | "openai"
    pub backend: String,
    pub url: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    /// Environment variable name holding the API key (keeps secrets off disk).
    pub api_key_env: Option<String>,
    pub ctx: Option<u32>,
    pub kv_type: String,
    /// "ask" | "reads" | "auto"
    pub mode: String,
}

// ---------- validators ----------

pub const KV_TYPES: [&str; 3] = ["f16", "q8_0", "q4_0"];
pub const MODES: [&str; 3] = ["ask", "reads", "auto"];

/// URL must parse and be http/https with a host.
pub fn valid_url(s: &str) -> Result<(), String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("url is empty".into());
    }
    let rest = if let Some(r) = s.strip_prefix("http://") {
        r
    } else if let Some(r) = s.strip_prefix("https://") {
        r
    } else {
        return Err("url must start with http:// or https://".into());
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err("url has no host".into());
    }
    Ok(())
}

pub fn valid_model(s: &str) -> Result<(), String> {
    if s.trim().is_empty() {
        Err("model is empty".into())
    } else {
        Ok(())
    }
}

/// Context size: a number >= 2048.
pub fn valid_ctx(s: &str) -> Result<u32, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(0); // 0 means "auto", caller maps to None
    }
    let n: u32 = s.parse().map_err(|_| format!("`{s}` is not a number"))?;
    if n < 2048 {
        return Err(format!("context must be >= 2048, got {n}"));
    }
    Ok(n)
}

pub fn valid_kv(s: &str) -> Result<String, String> {
    let s = s.trim().to_ascii_lowercase();
    if KV_TYPES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(format!("KV type must be one of {}", KV_TYPES.join(", ")))
    }
}

pub fn valid_mode(s: &str) -> Result<String, String> {
    let s = s.trim().to_ascii_lowercase();
    if MODES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(format!("mode must be one of {}", MODES.join(", ")))
    }
}

// ---------- rendering ----------

/// Deterministic config body. Round-trips through `toml` into `config::Config`.
pub fn render(a: &Answers) -> String {
    let mut s = format!("backend = \"{}\"\n", a.backend);
    if let Some(u) = a.url.as_deref().filter(|u| !u.is_empty()) {
        s.push_str(&format!("url = \"{}\"\n", u.replace('"', "")));
    }
    if let Some(m) = a.model.as_deref().filter(|m| !m.is_empty()) {
        s.push_str(&format!("model = \"{}\"\n", m.replace('"', "")));
    }
    if let Some(k) = a.api_key.as_deref().filter(|k| !k.is_empty()) {
        s.push_str(&format!("api_key = \"{}\"\n", k.replace('"', "")));
    }
    if let Some(e) = a.api_key_env.as_deref().filter(|e| !e.is_empty()) {
        s.push_str(&format!("api_key_env = \"{}\"\n", e.replace('"', "")));
    }
    if let Some(c) = a.ctx.filter(|c| *c >= 2048) {
        s.push_str(&format!("ctx = {c}\n"));
    }
    s.push_str(&format!("kv_type = \"{}\"\n", a.kv_type));
    s.push_str(&format!("mode = \"{}\"\n", a.mode));
    s.push_str("headroom_mib = 1024\nmin_ctx = 32768\ncompact_at = 0.75\nmap_tokens = 1024\nmax_steps = 60\nclaude_import = true\n");
    s
}

// ---------- writing ----------

/// Atomic write: temp file in the same dir, fsync, rename over the target.
/// On Unix the temp file is created with mode 0600 (set at creation, not after).
/// An existing target is kept as `<target>.bak`.
pub fn write(path: &Path, body: &str) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("toml.tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(body.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    if path.exists() {
        let bak = path.with_extension("toml.bak");
        let _ = std::fs::remove_file(&bak);
        if let Err(e) = std::fs::rename(path, &bak) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("backup failed: {e}"));
        }
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

// ---------- auto-detection ----------

/// Probe the two well-known local ports. `Some(name)` when something answers.
pub fn detect_running() -> (&'static str, Option<&'static str>) {
    let agent = ureq::Agent::config_builder()
        .timeout_per_call(Some(std::time::Duration::from_millis(400)))
        .build()
        .new_agent();
    let ollama = agent
        .get("http://127.0.0.1:11434/api/version")
        .call()
        .is_ok();
    let llama = agent.get("http://127.0.0.1:8080/health").call().is_ok();
    (
        "llamacpp",
        match (ollama, llama) {
            (true, _) => Some("ollama"),
            (_, true) => Some("llamacpp"),
            _ => None,
        },
    )
}

// ---------- interactive ----------

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::{
    cursor, execute, queue, terminal,
    terminal::{Clear, ClearType},
};
use std::io::{IsTerminal, Write as _};

struct Ui {
    lines: usize, // lines currently printed by the last prompt, to clear on redraw
}

impl Ui {
    fn new() -> Self {
        Ui { lines: 0 }
    }
    /// Clear what the previous prompt drew.
    fn clear(&mut self) {
        if self.lines > 0 {
            queue!(std::io::stdout(), cursor::MoveUp(self.lines as u16)).ok();
            for _ in 0..self.lines {
                queue!(
                    std::io::stdout(),
                    Clear(ClearType::All),
                    cursor::MoveDown(1)
                )
                .ok();
            }
            queue!(std::io::stdout(), cursor::MoveUp(self.lines as u16)).ok();
        }
        self.lines = 0;
    }
}

fn flush() {
    std::io::stdout().flush().ok();
}

/// Arrow-key list: Up/Down move, Enter confirms, Esc/Ctrl-C abort, `b`/Left goes back.
/// Returns Ok(index); Err(Back) / Err(Abort) as errors so callers `?`-propagate.
fn list(title: &str, items: &[String], mut sel: usize) -> Result<usize, String> {
    let mut ui = Ui::new();
    loop {
        ui.clear();
        println!("{}", zorvik::style::bold(title));
        for (i, it) in items.iter().enumerate() {
            if i == sel {
                println!(
                    "  {} {}",
                    zorvik::style::accent("▸"),
                    zorvik::style::bold(it)
                );
            } else {
                println!("    {}", zorvik::style::dim(it));
            }
        }
        println!(
            "{}",
            zorvik::style::dim("  up/down move · enter select · b back · esc quit")
        );
        ui.lines = items.len() + 2;
        flush();
        let Event::Key(k) = event::read().map_err(|e| e.to_string())? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => sel = sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1).min(items.len() - 1),
            KeyCode::Enter | KeyCode::Char(' ') => return Ok(sel),
            KeyCode::Left | KeyCode::Char('b') | KeyCode::BackTab => return Err("back".into()),
            KeyCode::Esc => return Err("abort".into()),
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err("abort".into());
            }
            _ => {}
        }
    }
}

/// Single line input with a default. Empty input takes the default.
/// `secret` masks what is typed. Returns Ok(String); Err("back"/"abort").
fn input(title: &str, default: &str, secret: bool) -> Result<String, String> {
    let mut buf = String::new();
    let mut ui = Ui::new();
    loop {
        ui.clear();
        let shown = if secret {
            "*".repeat(buf.chars().count())
        } else {
            buf.clone()
        };
        let prompt = format!(
            "{}{} {}",
            zorvik::style::bold(title),
            if default.is_empty() {
                String::new()
            } else {
                zorvik::style::dim(&format!("[{default}]"))
            },
            shown
        );
        println!("{prompt}");
        if secret {
            // Redraw with the cursor at the end of the mask.
        }
        ui.lines = 1;
        flush();
        let Event::Key(k) = event::read().map_err(|e| e.to_string())? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            KeyCode::Enter => {
                return Ok(if buf.trim().is_empty() {
                    default.into()
                } else {
                    buf
                });
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Esc => return Err("abort".into()),
            KeyCode::Char('w') if k.modifiers.contains(KeyModifiers::CONTROL) => buf.clear(),
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => buf.push(c),
            _ => {}
        }
    }
}

fn is_back(e: &str) -> bool {
    e == "back"
}
fn is_abort(e: &str) -> bool {
    e == "abort"
}

const TOTAL_STEPS: usize = 4;

/// Run the wizard interactively. Writes the config on success; returns the
/// path written. Esc/Ctrl-C anywhere aborts without writing.
pub fn run_interactive(global: &Path) -> Result<(), String> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(
            "setup needs an interactive terminal; use `zorvik setup --yes --backend … --model …`"
                .into(),
        );
    }
    terminal::enable_raw_mode().map_err(|e| e.to_string())?;
    let r = run_steps(global);
    terminal::disable_raw_mode().ok();
    execute!(std::io::stdout(), cursor::Show).ok();
    r
}

fn run_steps(global: &Path) -> Result<(), String> {
    let mut a = Answers::default();
    let mut step = 0usize;
    while step < TOTAL_STEPS {
        let r = match step {
            0 => backend_step(&mut a),
            1 => model_step(&mut a),
            2 => safety_step(&mut a),
            _ => review_step(&a, global),
        };
        match r {
            Ok(()) => step += 1,
            Err(e) if is_back(&e) => {
                step = step.saturating_sub(1);
                // Re-enter the step we came from so its answer is re-asked.
                continue;
            }
            Err(e) if is_abort(&e) => {
                println!(
                    "\n{}",
                    zorvik::style::hint("cancelled; nothing was written")
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn step_header(n: usize, title: &str) -> String {
    format!(
        "{} {}",
        zorvik::style::dim(&format!("[{n}/{TOTAL_STEPS}]")),
        zorvik::style::bold(title)
    )
}

fn backend_step(a: &mut Answers) -> Result<(), String> {
    println!("{}", step_header(1, "Backend"));
    let running = detect_running().1;
    let items: Vec<String> = vec![
        "Local (llama.cpp) · 127.0.0.1:8080".into(),
        "Ollama · 127.0.0.1:11434".into(),
        "OpenAI-compatible".into(),
    ];
    let default = match running {
        Some("ollama") => {
            println!("{}", zorvik::style::ok("Found Ollama running."));
            1
        }
        Some("llamacpp") => {
            println!("{}", zorvik::style::ok("Found llama-server running."));
            0
        }
        _ => 0,
    };
    let sel = list("Where does the model run?", &items, default)?;
    a.backend = ["llamacpp", "ollama", "openai"][sel].into();
    a.url = Some(match a.backend.as_str() {
        "ollama" => "http://127.0.0.1:11434".into(),
        _ => "http://127.0.0.1:8080".into(),
    });
    Ok(())
}

fn model_step(a: &mut Answers) -> Result<(), String> {
    println!("{}", step_header(2, "Model"));
    match a.backend.as_str() {
        "openai" => {
            let key = input(
                "API key (enter to skip, or set later with ZORVIK_API_KEY) ",
                "",
                true,
            )?;
            if !key.trim().is_empty() {
                a.api_key = Some(key);
            } else {
                a.api_key_env = Some("ZORVIK_API_KEY".into());
            }
            let m = input("Model ", "gpt-4o", false)?;
            valid_model(&m)?;
            a.model = Some(m);
        }
        "ollama" => {
            let m = input("Model ", "qwen2.5-coder:14b", false)?;
            valid_model(&m)?;
            a.model = Some(m);
        }
        _ => {
            // llama.cpp: model is a HF repo spec; empty = auto-pick by VRAM.
            let m = input(
                "Model (blank = auto-pick, e.g. Qwen/Qwen2.5-Coder-7B-Instruct-GGUF) ",
                "",
                false,
            )?;
            if !m.trim().is_empty() {
                a.model = Some(m);
            }
            // Context size: blank = auto from free VRAM; must be >= 2048 if set.
            loop {
                let c = input("Context size (blank = auto, min 2048) ", "", false)?;
                match valid_ctx(&c) {
                    Ok(n) => {
                        a.ctx = if n == 0 { None } else { Some(n) };
                        break;
                    }
                    Err(e) => println!("  {}", zorvik::style::warn(&e)),
                }
            }
            // KV cache type from the allowed list; re-ask until valid.
            let kv = loop {
                let kv = input(
                    &format!("KV cache type ({}) ", KV_TYPES.join(" | ")),
                    "q8_0",
                    false,
                )?;
                match valid_kv(&kv) {
                    Ok(k) => break k,
                    Err(e) => println!("  {}", zorvik::style::warn(&e)),
                }
            };
            a.kv_type = kv;
        }
    }
    Ok(())
}

fn safety_step(a: &mut Answers) -> Result<(), String> {
    println!("{}", step_header(3, "Safety"));
    let items: Vec<String> = vec![
        "ask    confirm every tool call".into(),
        "reads  auto-approve read-only tools (recommended)".into(),
        "auto   everything runs without asking, except dangerous ones".into(),
    ];
    let sel = list("Permission mode", &items, 1)?;
    let mode = ["ask", "reads", "auto"][sel].to_string();
    if mode == "auto" {
        let confirm = list(
            "auto runs commands without asking, except dangerous ones. Continue?",
            &[
                zorvik::style::bold("Yes, use auto").to_string(),
                "No, go back to reads".to_string(),
            ],
            1,
        )?;
        if confirm != 0 {
            a.mode = "reads".into();
            return Ok(());
        }
    }
    a.mode = mode;
    Ok(())
}

fn review_step(a: &Answers, global: &Path) -> Result<(), String> {
    println!("{}", step_header(4, "Review"));
    let w = zorvik::style::width().saturating_sub(2).min(72);
    let mut rows = vec![
        ("Backend", a.backend.clone()),
        ("URL", a.url.clone().unwrap_or_default()),
    ];
    if let Some(m) = &a.model {
        rows.push((
            "Model",
            zorvik::style::truncate_mid(m, w.saturating_sub(10)),
        ));
    }
    match (&a.api_key_env, &a.api_key) {
        (Some(e), _) => rows.push(("API key", format!("env {e}"))),
        (None, Some(_)) => rows.push(("API key", "(stored, hidden)".into())),
        _ => {}
    }
    rows.push(("KV cache", a.kv_type.clone()));
    rows.push(("Permission mode", a.mode.clone()));
    rows.push((
        "Writes to",
        zorvik::style::truncate_mid(&global.display().to_string(), w),
    ));
    for (k, v) in rows {
        let pad = w.saturating_sub(v.chars().count());
        println!("  {k}{}{v}", " ".repeat(pad));
    }
    let sel = list(
        "Write this config?",
        &["yes, write it".into(), "no, cancel".into()],
        0,
    )?;
    if sel != 0 {
        return Ok(());
    }
    write(global, &render(a))?;
    println!(
        "{}",
        zorvik::style::ok(&format!("wrote {}", global.display()))
    );
    println!(
        "{}",
        zorvik::style::hint("run `zorvik` to start, `zorvik doctor` if anything looks off")
    );
    Ok(())
}

/// Non-interactive path: `zorvik setup --yes --backend … [--url …] [--model …] [--mode …]`.
/// Used in docs and CI; same validators and writer as the wizard.
pub struct Yes {
    pub backend: String,
    pub url: Option<String>,
    pub model: Option<String>,
    pub mode: String,
}

pub fn run_yes(y: &Yes, global: &Path) -> Result<(), String> {
    let backend = valid_backend(&y.backend)?;
    let mode = valid_mode(&y.mode)?;
    let url = match backend.as_str() {
        "ollama" => Some(
            y.url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:11434".into()),
        ),
        "llamacpp" => Some(
            y.url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:8080".into()),
        ),
        _ => y.url.clone(),
    };
    if let Some(u) = &url {
        valid_url(u)?;
    }
    let mut a = Answers {
        backend,
        url,
        mode,
        ..Default::default()
    };
    if let Some(m) = &y.model {
        valid_model(m)?;
        a.model = Some(m.clone());
    }
    write(global, &render(&a))?;
    println!(
        "{}",
        zorvik::style::ok(&format!("wrote {}", global.display()))
    );
    Ok(())
}

fn valid_backend(s: &str) -> Result<String, String> {
    let s = s.trim().to_ascii_lowercase();
    match s.as_str() {
        "llamacpp" | "llama.cpp" | "llama" | "local" => Ok("llamacpp".into()),
        "ollama" => Ok("ollama".into()),
        "openai" | "openai-compatible" => Ok("openai".into()),
        _ => Err(format!(
            "backend must be llamacpp, ollama or openai, got `{s}`"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validators() {
        assert!(valid_url("http://127.0.0.1:8080").is_ok());
        assert!(valid_url("https://api.openai.com/v1").is_ok());
        assert!(valid_url("").is_err());
        assert!(valid_url("ftp://x").is_err());
        assert!(valid_url("http://").is_err());
        assert!(valid_url("nope").is_err());
    }

    #[test]
    fn ctx_and_kv_validators() {
        assert_eq!(valid_ctx("4096").unwrap(), 4096);
        assert_eq!(valid_ctx("").unwrap(), 0); // auto
        assert!(valid_ctx("2047").is_err());
        assert!(valid_ctx("big").is_err());
        assert!(valid_kv("q4_0").is_ok());
        assert!(valid_kv("Q8_0").is_ok());
        assert!(valid_kv("q4_1").is_err());
        assert!(valid_mode("auto").is_ok());
        assert!(valid_mode("yeet").is_err());
    }

    #[test]
    fn render_round_trips_through_config_load() {
        let a = Answers {
            api_key: None,
            backend: "ollama".into(),
            url: Some("http://127.0.0.1:11434".into()),
            model: Some("qwen2.5-coder:14b".into()),
            api_key_env: Some("ZORVIK_API_KEY".into()),
            ctx: Some(8192),
            kv_type: "q8_0".into(),
            mode: "reads".into(),
        };
        let body = render(&a);
        let table: toml::Table = body.parse().unwrap();
        let cfg: zorvik::config::Config = toml::Value::Table(table).try_into().unwrap();
        assert_eq!(cfg.backend, "ollama");
        assert_eq!(cfg.url.as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(cfg.model.as_deref(), Some("qwen2.5-coder:14b"));
        assert_eq!(cfg.api_key_env.as_deref(), Some("ZORVIK_API_KEY"));
        assert_eq!(cfg.ctx, Some(8192));
        assert_eq!(cfg.mode, "reads");
        // defaults survived
        assert_eq!(cfg.kv_type, "q8_0");
        assert_eq!(cfg.min_ctx, 32768);
    }

    #[test]
    fn write_is_atomic_and_0600() {
        let dir = std::env::temp_dir().join(format!("zorvik-wiz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.toml");
        write(&p, "backend = \"ollama\"\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "backend = \"ollama\"\n"
        );
        // overwrite keeps a backup and stays 0600
        write(&p, "backend = \"openai\"\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(p.with_extension("toml.bak")).unwrap(),
            "backend = \"ollama\"\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "config must be 0600, got {mode:o}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn yes_path_validates_and_renders() {
        let dir = std::env::temp_dir().join(format!("zorvik-wiz-yes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.toml");
        run_yes(
            &Yes {
                backend: "ollama".into(),
                url: None,
                model: Some("m".into()),
                mode: "reads".into(),
            },
            &p,
        )
        .unwrap();
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("http://127.0.0.1:11434")
        );
        let bad = Yes {
            backend: "wat".into(),
            url: None,
            model: None,
            mode: "reads".into(),
        };
        assert!(run_yes(&bad, &p).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
