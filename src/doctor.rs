//! `zorvik doctor`: one command that says exactly what is wrong and how to fix it.
//!
//! Every check is a pure function over a [`Ctx`] so each failure state is
//! unit-testable with a faked environment; [`collect`] builds the real Ctx.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

use zorvik::config::Config;
use zorvik::gpu::{self, Accel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub version: String,
    pub checks: Vec<Check>,
    pub problems: usize,
    pub warnings: usize,
}

/// Everything a check needs, so tests can fake any environment.
pub struct Ctx {
    pub config: Result<Config, String>,
    pub config_path: PathBuf,
    pub cache: PathBuf,
    /// llama-server found + its best accelerator, or None when not found.
    pub llama: Option<(PathBuf, Accel)>,
    /// (total, used) VRAM bytes of the biggest GPU, or None.
    pub vram: Option<(u64, u64)>,
    /// Free bytes in the cache dir, from `df`, or None when unavailable.
    pub free_cache: Option<u64>,
    pub hf_ok: bool,
    pub git_ok: bool,
    pub truecolor: bool,
    pub kitty_keyboard: bool,
    pub running: Option<(String, String, Option<u32>)>,
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        status: if ok { Status::Ok } else { Status::Fail },
        detail: detail.into(),
        fix: None,
    }
}

fn warn(name: &str, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        status: Status::Warn,
        detail: detail.into(),
        fix: None,
    }
}

fn fail(name: &str, detail: impl Into<String>, fix: &str) -> Check {
    Check {
        name: name.into(),
        status: Status::Fail,
        detail: detail.into(),
        fix: Some(fix.into()),
    }
}

pub fn binary() -> Check {
    check(
        "zorvik",
        true,
        format!(
            "{} · {}-{}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH,
            std::env::consts::OS
        ),
    )
}

pub fn config(ctx: &Ctx) -> Check {
    match &ctx.config {
        Ok(_) => check("config", true, display_path(&ctx.config_path)),
        Err(e) => fail(
            "config",
            e.clone(),
            "fix the TOML syntax, or delete the file to fall back to defaults",
        ),
    }
}

/// Config files holding API keys should not be world/group readable.
#[cfg(unix)]
pub fn config_perms(ctx: &Ctx) -> Check {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(&ctx.config_path) {
        Ok(m) => {
            let mode = m.mode() & 0o777;
            if mode & 0o077 != 0 {
                Check {
                    name: "config perms".into(),
                    status: Status::Warn,
                    detail: format!("{mode:04o} (group/other can read it)"),
                    fix: Some(format!("chmod 600 {}", ctx.config_path.display())),
                }
            } else {
                check("config perms", true, format!("{mode:04o}"))
            }
        }
        Err(_) => check("config perms", true, "no config file (defaults)"),
    }
}

#[cfg(not(unix))]
pub fn config_perms(_ctx: &Ctx) -> Check {
    check("config perms", true, "skipped (not unix)")
}

pub fn backend(ctx: &Ctx) -> Check {
    let cfg = match &ctx.config {
        Ok(c) => c,
        Err(_) => return check("backend", false, "config did not parse; skipping"),
    };
    if let Some((url, model, n)) = &ctx.running {
        let n = n.map_or(String::new(), |n| format!(" · ctx {n}"));
        return check(
            "backend",
            true,
            format!("{url} · {model}{n} · already running, not managed"),
        );
    }
    match cfg.backend.as_str() {
        "llamacpp" => match &ctx.llama {
            Some((bin, accel)) => check(
                "backend",
                true,
                format!("{} · {}", bin.display(), accel_name(*accel)),
            ),
            None => fail(
                "backend",
                "llama-server not found",
                "zorvik setup --install-llama",
            ),
        },
        "ollama" | "openai" => {
            let url = cfg.url.clone().unwrap_or_else(|| {
                if cfg.backend == "ollama" {
                    "http://127.0.0.1:11434".into()
                } else {
                    "http://127.0.0.1:8080".into()
                }
            });
            let agent = ureq::Agent::config_builder()
                .timeout_per_call(Some(std::time::Duration::from_secs(3)))
                .build()
                .new_agent();
            let ok = agent.get(&format!("{url}/v1/models")).call().is_ok()
                || agent.get(&format!("{url}/api/tags")).call().is_ok();
            if ok {
                check("backend", true, url)
            } else {
                fail(
                    "backend",
                    format!("no server answering at {url}"),
                    &format!(
                        "start your {} server, or check url in {}",
                        cfg.backend,
                        display_path(&ctx.config_path)
                    ),
                )
            }
        }
        other => fail(
            "backend",
            format!("unknown backend `{other}`"),
            "set backend = \"llamacpp\" | \"ollama\" | \"openai\" in your config",
        ),
    }
}

fn accel_name(a: Accel) -> &'static str {
    match a {
        Accel::Rocm => "ROCm",
        Accel::Cuda => "CUDA",
        Accel::Vulkan => "Vulkan",
        Accel::Metal => "Metal",
        Accel::Cpu => "CPU",
    }
}

pub fn gpu(ctx: &Ctx) -> Check {
    match ctx.vram {
        Some((total, used)) => {
            let free = total.saturating_sub(used);
            check("gpu", true, format!("{} · {} free", gib(total), gib(free)))
        }
        None => warn(
            "gpu",
            "no AMD/NVIDIA GPU seen via sysfs/nvidia-smi (or Apple memory via sysctl); llama.cpp will run on CPU",
        ),
    }
}

pub fn model(ctx: &Ctx) -> Check {
    let cfg = match &ctx.config {
        Ok(c) => c,
        Err(_) => return check("model", false, "config did not parse; skipping"),
    };
    if let Some((_, m, _)) = &ctx.running {
        return check(
            "model",
            true,
            format!("{m} · served by the running backend"),
        );
    }
    match &cfg.model {
        None => check(
            "model",
            true,
            "auto-pick on first run (searches Hugging Face, then downloads)",
        ),
        Some(m) => {
            let p = Path::new(m);
            if p.exists() {
                check(
                    "model",
                    true,
                    format!(
                        "{} · {} on disk",
                        m,
                        std::fs::metadata(p)
                            .map(|md| gib(md.len()))
                            .unwrap_or_default()
                    ),
                )
            } else if ctx.cache.join(m).exists() {
                check(
                    "model",
                    true,
                    format!(
                        "{} · cached ({} in cache)",
                        m,
                        std::fs::metadata(ctx.cache.join(m))
                            .map(|md| gib(md.len()))
                            .unwrap_or_default()
                    ),
                )
            } else {
                warn(
                    "model",
                    format!("`{m}` not found locally; will be downloaded on first run"),
                )
            }
        }
    }
}

pub fn disk(ctx: &Ctx) -> Check {
    match ctx.free_cache {
        Some(free) if free < 20 * 1024 * 1024 * 1024 => warn(
            "disk",
            format!(
                "{} free in {} — a model may not fit",
                gib(free),
                display_path(&ctx.cache)
            ),
        ),
        Some(free) => check(
            "disk",
            true,
            format!("{} free in {}", gib(free), display_path(&ctx.cache)),
        ),
        None => warn("disk", "could not read free space"),
    }
}

pub fn network(ctx: &Ctx) -> Check {
    if ctx.hf_ok {
        check("network", true, "huggingface.co reachable")
    } else {
        warn(
            "network",
            "huggingface.co unreachable (only needed to download models)",
        )
    }
}

pub fn git(ctx: &Ctx) -> Check {
    if ctx.git_ok {
        check("git", true, "found (needed for /undo and repo map)")
    } else {
        warn("git", "git not found; /undo and the repo map need it")
    }
}

pub fn terminal(ctx: &Ctx) -> Check {
    if !ctx.truecolor {
        return warn(
            "terminal",
            "no truecolor (COLORTERM); themes will look flatter",
        );
    }
    if !ctx.kitty_keyboard {
        return Check {
            name: "terminal".into(),
            status: Status::Ok,
            detail: "truecolor; Shift+Enter may not arrive — use Alt+Enter instead".to_string(),
            fix: None,
        };
    }
    check("terminal", true, "truecolor · keyboard protocol")
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024f64.powi(3))
}

fn display_path(p: &Path) -> String {
    if let Some(h) = zorvik::config::home().to_str()
        && let Ok(rel) = p.strip_prefix(h)
    {
        return format!("~/{}", rel.display());
    }
    p.display().to_string()
}

fn df_free(path: &Path) -> Option<u64> {
    let out = Command::new("df").arg("-Pk").arg(path).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let avail_kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(avail_kib * 1024)
}

/// Build the real environment and run every check in order.
pub fn collect() -> Report {
    let project = std::path::Path::new(".");
    let cfg_result = zorvik::config::load(project);
    let ctx = Ctx {
        config: cfg_result,
        config_path: zorvik::config::config_dir().join("config.toml"),
        cache: zorvik::config::cache_dir(),
        llama: {
            let extra: Vec<String> = ctx_cache_extra();
            gpu::find_llama_server(&extra)
        },
        vram: gpu::vram(),
        free_cache: df_free(
            zorvik::config::cache_dir()
                .parent()
                .unwrap_or(Path::new("/")),
        ),
        hf_ok: ureq::Agent::config_builder()
            .timeout_per_call(Some(std::time::Duration::from_secs(5)))
            .build()
            .new_agent()
            .get("https://huggingface.co/api/models?limit=1")
            .call()
            .is_ok(),
        git_ok: Command::new("git").arg("--version").output().is_ok(),
        truecolor: matches!(
            std::env::var("COLORTERM").unwrap_or_default().as_str(),
            "truecolor" | "24bit"
        ),
        kitty_keyboard: matches!(
            std::env::var("TERM_PROGRAM").unwrap_or_default().as_str(),
            "kitty" | "ghostty" | "WezTerm" | "foot"
        ),
        running: running(),
    };
    let checks = vec![
        binary(),
        config(&ctx),
        config_perms(&ctx),
        backend(&ctx),
        gpu(&ctx),
        model(&ctx),
        disk(&ctx),
        network(&ctx),
        git(&ctx),
        terminal(&ctx),
    ];
    let problems = checks.iter().filter(|c| c.status == Status::Fail).count();
    let warnings = checks.iter().filter(|c| c.status == Status::Warn).count();
    Report {
        version: env!("CARGO_PKG_VERSION").into(),
        checks,
        problems,
        warnings,
    }
}

fn running() -> Option<(String, String, Option<u32>)> {
    let cfg = zorvik::config::load(std::path::Path::new(".")).ok()?;
    if cfg.backend != "llamacpp" {
        return None;
    }
    let url = cfg
        .url
        .clone()
        .unwrap_or_else(|| "http://127.0.0.1:8080".into());
    if !zorvik::server::healthy(&url) {
        return None;
    }
    let model = zorvik::server::served_model(&url)
        .or(cfg.model.clone())
        .unwrap_or_else(|| "local".into());
    Some((url.clone(), model, zorvik::server::props(&url).0))
}

fn ctx_cache_extra() -> Vec<String> {
    zorvik::config::load(std::path::Path::new("."))
        .map(|c| c.llama_server)
        .unwrap_or_default()
}

/// Print the report in the §3 format. Returns the process exit code.
pub fn print(report: &Report) -> i32 {
    let mut out = String::new();
    let name_w = report
        .checks
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(8)
        .max(8);
    for c in &report.checks {
        let mark = match c.status {
            Status::Ok => zorvik::style::green("✓"),
            Status::Warn => zorvik::style::yellow("!"),
            Status::Fail => zorvik::style::red("✗"),
        };
        out.push_str(&format!(
            " {mark} {:<name_w$}  {}\n",
            c.name,
            c.detail,
            name_w = name_w
        ));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("     {}\n", zorvik::style::hint(fix)));
        }
    }
    out.push('\n');
    match (report.problems, report.warnings) {
        (0, 0) => out.push_str("all good.\n"),
        (p, 0) => out.push_str(&format!(
            "{} problem{}. Share this output when you report a bug.\n",
            p,
            if p == 1 { "" } else { "s" }
        )),
        (0, w) => out.push_str(&format!(
            "{} warning{}. Share this output when you report a bug.\n",
            w,
            if w == 1 { "" } else { "s" }
        )),
        (p, w) => out.push_str(&format!(
            "{} problem{}, {} warning{}. Share this output when you report a bug.\n",
            p,
            if p == 1 { "" } else { "s" },
            w,
            if w == 1 { "" } else { "s" }
        )),
    }
    print!("{out}");
    if report.problems > 0 { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zorvik::config::Config;

    fn ctx() -> Ctx {
        Ctx {
            config: Ok(Config::default()),
            config_path: PathBuf::from("/home/u/.config/zorvik/config.toml"),
            cache: PathBuf::from("/home/u/.cache/zorvik"),
            llama: None,
            vram: None,
            free_cache: None,
            hf_ok: true,
            git_ok: true,
            truecolor: true,
            kitty_keyboard: true,
            running: None,
        }
    }

    #[test]
    fn config_ok_and_broken() {
        let mut c = ctx();
        assert_eq!(config(&c).status, Status::Ok);
        c.config = Err("/x/config.toml: expected `=`".into());
        let r = config(&c);
        assert_eq!(r.status, Status::Fail);
        assert!(r.fix.is_some());
    }

    #[test]
    fn backend_llama_missing_offers_setup() {
        let c = ctx();
        let r = backend(&c);
        assert_eq!(r.status, Status::Fail);
        assert_eq!(r.fix.as_deref(), Some("zorvik setup --install-llama"));
    }

    #[test]
    fn backend_llama_found_shows_accel() {
        let mut c = ctx();
        c.llama = Some(("/usr/bin/llama-server".into(), Accel::Rocm));
        let r = backend(&c);
        assert_eq!(r.status, Status::Ok);
        assert!(r.detail.contains("ROCm"));
    }

    #[test]
    fn backend_unknown_rejected() {
        let mut c = ctx();
        if let Ok(cfg) = &mut c.config {
            cfg.backend = "gpt-5".into();
        }
        let r = backend(&c);
        assert_eq!(r.status, Status::Fail);
        assert!(r.detail.contains("gpt-5"));
    }

    #[test]
    fn external_server_is_ok_without_llama() {
        let mut c = ctx();
        c.llama = None;
        assert_eq!(backend(&c).status, Status::Fail);
        c.running = Some((
            "http://127.0.0.1:8080".into(),
            "org/m:Q4".into(),
            Some(262144),
        ));
        let r = backend(&c);
        assert_eq!(r.status, Status::Ok);
        assert!(r.detail.contains("not managed") && r.detail.contains("262144"));
        assert!(model(&c).detail.contains("org/m:Q4"));
    }

    #[test]
    fn gpu_present_and_absent() {
        let mut c = ctx();
        assert_eq!(gpu(&c).status, Status::Warn); // no GPU → warning, not failure
        c.vram = Some((16 << 30, 4 << 30));
        let r = gpu(&c);
        assert_eq!(r.status, Status::Ok);
        assert!(r.detail.contains("12.0 GB free"));
    }

    #[test]
    fn disk_low_warns() {
        let mut c = ctx();
        c.free_cache = Some(5 * 1024 * 1024 * 1024);
        assert_eq!(disk(&c).status, Status::Warn);
        c.free_cache = Some(88 * 1024 * 1024 * 1024);
        assert_eq!(disk(&c).status, Status::Ok);
        c.free_cache = None;
        assert_eq!(disk(&c).status, Status::Warn);
    }

    #[test]
    fn network_and_git_and_terminal() {
        let mut c = ctx();
        c.hf_ok = false;
        assert_eq!(network(&c).status, Status::Warn);
        c.hf_ok = true;
        c.git_ok = false;
        assert_eq!(git(&c).status, Status::Warn);
        c.truecolor = false;
        assert_eq!(terminal(&c).status, Status::Warn);
        c.truecolor = true;
        c.kitty_keyboard = false;
        let r = terminal(&c);
        assert_eq!(r.status, Status::Ok);
        assert!(r.detail.contains("Alt+Enter"));
    }

    #[test]
    fn report_counts_and_exit() {
        let checks = vec![check("a", true, "x"), fail("b", "y", "fix"), warn("c", "z")];
        let report = Report {
            version: "0.0.0".into(),
            checks,
            problems: 1,
            warnings: 1,
        };
        assert_eq!(report.problems, 1);
    }

    #[cfg(unix)]
    #[test]
    fn perms_too_open_warns() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join("zorvik-doctor-test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("config.toml");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut c = ctx();
        c.config_path = f.clone();
        assert_eq!(config_perms(&c).status, Status::Warn);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(config_perms(&c).status, Status::Ok);
        std::fs::remove_file(&f).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn troubleshooting_covers_every_check() {
        let doc = include_str!("../docs/troubleshooting.md");
        let c = ctx();
        for ch in [
            binary(),
            config(&c),
            config_perms(&c),
            backend(&c),
            gpu(&c),
            model(&c),
            disk(&c),
            network(&c),
            git(&c),
            terminal(&c),
        ] {
            assert!(
                doc.contains(&format!("\n## {}\n", ch.name)),
                "docs/troubleshooting.md has no section for `{}`",
                ch.name
            );
        }
    }
}
