use crate::config::{Config, cache_dir};
use crate::download::{self, Progress};
use crate::{gpu, pick};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A ready backend. Owns the llama-server child if we started it; dropping kills it.
pub struct Server {
    pub url: String,
    pub model: String,
    pub child: Option<Child>,
    /// Context window per slot in tokens; compaction budget.
    pub ctx: u32,
    /// llama-server slots (parallel sequences), one per subagent role up to what fits in VRAM.
    pub slots: usize,
    /// Human-readable lines on how the backend was chosen, printed at startup.
    pub report: Vec<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub fn healthy(url: &str) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .into();
    // llama.cpp: /health; Ollama and OpenAI-style servers: /v1/models.
    ["/health", "/v1/models"]
        .iter()
        .any(|p| agent.get(format!("{url}{p}")).call().is_ok())
}

/// Per-slot n_ctx and total slots of a running llama-server.
pub fn props(url: &str) -> (Option<u32>, Option<usize>) {
    let v: serde_json::Value = ureq::get(format!("{url}/props"))
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_json().ok())
        .unwrap_or_default();
    (
        v["default_generation_settings"]["n_ctx"]
            .as_u64()
            .map(|n| n as u32),
        v["total_slots"].as_u64().map(|n| n as usize),
    )
}

pub fn served_model(url: &str) -> Option<String> {
    let v: serde_json::Value = ureq::get(format!("{url}/v1/models"))
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    first_model(&v)
}

fn first_model(v: &serde_json::Value) -> Option<String> {
    v["data"][0]["id"].as_str().map(String::from)
}

/// Plain start: no progress, not cancellable. Used by `zorvik setup` and the
/// non-TUI paths; the TUI uses [`start_ex`] on a worker thread.
pub fn start(cfg: &Config) -> Result<Server, String> {
    start_ex(cfg, &AtomicBool::new(false), &download::stderr_notify())
}

/// Start with progress events and cooperative cancellation (Ctrl-C at the
/// startup screen). `cancel` aborts the download (the `.part` stays for resume)
/// or kills a half-started llama-server.
pub fn start_ex(
    cfg: &Config,
    cancel: &AtomicBool,
    notify: &(dyn Fn(Progress) + Sync),
) -> Result<Server, String> {
    let url = cfg.url.clone().unwrap_or_else(|| {
        if cfg.backend == "ollama" {
            "http://127.0.0.1:11434"
        } else {
            "http://127.0.0.1:8080"
        }
        .into()
    });
    if cfg.backend != "llamacpp" && cfg.model.is_none() {
        return Err(format!(
            "backend {} needs model = \"...\" in config",
            cfg.backend
        ));
    }
    let model = cfg.model.clone().unwrap_or_else(|| "local".into());
    if healthy(&url) {
        // Config ctx wins (lets you compact early); else ask llama.cpp; else the minimum we plan for.
        let (pctx, slots) = props(&url);
        let ctx = match (cfg.ctx, pctx) {
            (Some(c), Some(p)) => c.min(p),
            (c, p) => p.or(c).unwrap_or(cfg.min_ctx),
        };
        let model = match cfg.backend.as_str() {
            "llamacpp" => served_model(&url).unwrap_or(model),
            _ => model,
        };
        let slots = slots.unwrap_or(1);
        let report = vec![format!(
            "backend: {} at {url} (already running, not managed), ctx {ctx}, {slots} slots",
            cfg.backend
        )];
        return Ok(Server {
            url,
            model,
            child: None,
            ctx,
            slots,
            report,
        });
    }
    if cfg.backend != "llamacpp" {
        return Err(format!("{} not reachable at {url}", cfg.backend));
    }

    let mut report = vec![];
    let (bin, accel) = gpu::find_llama_server(&cfg.llama_server).ok_or(
        "no llama-server found: put it on PATH or set llama_server = [\"/path\"] in config",
    )?;
    report.push(format!("llama-server: {} ({accel:?})", bin.display()));
    if accel == gpu::Accel::Cpu {
        report.push("WARN: CPU-only build, generation will be slow".into());
    }

    let mut args: Vec<String> = vec![];
    let ctx = match &cfg.model {
        Some(m) => {
            // Download first so the wait is visible and resumable (SHIP_PLAN P4).
            let local = download::ensure(m, cancel, notify)?;
            match local {
                Some(p) => {
                    args.extend(["-m".into(), p.display().to_string()]);
                    report.push(format!("model: {m} (cached at {})", p.display()));
                }
                None => {
                    if m.ends_with(".gguf") || Path::new(m).exists() {
                        args.extend(["-m".into(), m.clone()]);
                    } else {
                        args.extend(["-hf".into(), m.clone()]);
                    }
                    report.push(format!("model: {m} (from config)"));
                }
            }
            cfg.ctx.unwrap_or(cfg.min_ctx)
        }
        None => {
            let (total, used) = gpu::vram()
                .ok_or("cannot read VRAM from /sys/class/drm; set model and ctx in config")?;
            let free_mib = total.saturating_sub(used) >> 20;
            let c = pick::pick(free_mib, cfg.headroom_mib, &cfg.kv_type, cfg.min_ctx, cfg.ctx).ok_or(format!(
                "nothing in the catalog fits {free_mib} MiB free VRAM (min ctx {}); free VRAM or set model/ctx",
                cfg.min_ctx
            ))?;
            report.push(format!("model: {} ctx {}", c.model.name, c.ctx));
            report.push(format!("why: {}", c.why));
            args.extend(["-hf".into(), c.model.hf.into()]);
            c.ctx
        }
    };
    let port = url
        .rsplit(':')
        .next()
        .and_then(|p| p.trim_end_matches('/').parse::<u16>().ok())
        .ok_or("url needs an explicit port")?;
    let slots = cache_dir().join("slots");
    std::fs::create_dir_all(&slots).map_err(|e| format!("{}: {e}", slots.display()))?;
    #[rustfmt::skip]
    args.extend([
        "-ngl", "999", "-fa", "on",
        "-ctk", &cfg.kv_type, "-ctv", &cfg.kv_type,
        "--cache-reuse", "256", "--jinja", "--no-kv-unified",
        "--host", "127.0.0.1", "--port", &port.to_string(),
    ].map(String::from));
    args.extend(["--slot-save-path".into(), slots.display().to_string()]);

    // One slot per subagent role, as many as fit: llama-server exits if the KV can't be allocated, and a load
    // that leaves less than headroom_mib free is killed too; then retry with one slot fewer. Measured, not
    // estimated (KV per token of an arbitrary GGUF is unknown). shortcut: each retry reloads the weights.
    let log_path = cache_dir().join("llama-server.log");
    for n in (1..=crate::swarm::ROLES.len()).rev() {
        let log =
            std::fs::File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
        // -c is the total; --no-kv-unified gives each slot ctx tokens of its own.
        let mut child = gpu::llama_cmd(&bin)
            .args(&args)
            .args([
                "-np".to_string(),
                n.to_string(),
                "-c".into(),
                (ctx as usize * n).to_string(),
            ])
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
        // Model load can take minutes; poll /health with a spinner-friendly log tail.
        let t = Instant::now();
        let mut died = None;
        let mut last_log = 0u64;
        while !healthy(&url) {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("cancelled".into());
            }
            if let Ok(Some(st)) = child.try_wait() {
                died = Some(st);
                break;
            }
            if t.elapsed() > Duration::from_secs(1800) {
                let _ = child.kill();
                return Err(format!(
                    "llama-server not healthy after 30 min; see {}",
                    log_path.display()
                ));
            }
            // Last non-empty log line, at most once a second.
            if let Ok(meta) = std::fs::metadata(&log_path)
                && meta.len() != last_log
                && t.elapsed().as_secs() >= 1
                && let Some(line) = tail_line(&log_path)
            {
                last_log = meta.len();
                notify(Progress::Log(line));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if let Some(st) = died {
            report.push(format!(
                "WARN: llama-server exited ({st}) with {n} slots; see {}",
                log_path.display()
            ));
            continue;
        }
        let free = gpu::vram().map(|(t, u)| t.saturating_sub(u) >> 20);
        if n > 1 && free.is_some_and(|f| f < cfg.headroom_mib) {
            let _ = child.kill();
            let _ = child.wait();
            report.push(format!(
                "{n} slots leave {} MiB free < headroom {}; retrying with fewer",
                free.unwrap(),
                cfg.headroom_mib
            ));
            continue;
        }
        report.push(format!("log: {}", log_path.display()));
        report.push(format!(
            "ready in {:.1}s, {n} slots x ctx {ctx}, {} MiB VRAM free",
            t.elapsed().as_secs_f64(),
            free.map_or("?".into(), |f| f.to_string())
        ));
        return Ok(Server {
            url,
            model,
            child: Some(child),
            ctx,
            slots: n,
            report,
        });
    }
    Err(format!(
        "llama-server failed to start even with 1 slot; see {}",
        log_path.display()
    ))
}

/// Last non-empty line of a file (cheap: reads the tail).
fn tail_line(path: &Path) -> Option<String> {
    use std::io::Seek;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(4096);
    f.seek(std::io::SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    std::io::Read::read_to_string(&mut f, &mut buf).ok()?;
    buf.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    #[test]
    fn first_model_reads_v1_models() {
        let v = serde_json::json!({"data": [{"id": "unsloth/Qwen4-35B-A3B-GGUF:UD-Q3_K_XL"}]});
        assert_eq!(
            super::first_model(&v).as_deref(),
            Some("unsloth/Qwen4-35B-A3B-GGUF:UD-Q3_K_XL")
        );
        assert_eq!(super::first_model(&serde_json::json!({})), None);
    }
}
