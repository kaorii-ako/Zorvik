use crate::config::{cache_dir, Config};
use crate::{gpu, pick};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A ready backend. Owns the llama-server child if we started it; dropping kills it.
pub struct Server {
    pub url: String,
    pub model: String,
    pub child: Option<Child>,
    /// Context window in tokens; compaction budget.
    pub ctx: u32,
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

fn healthy(url: &str) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(2))).build().into();
    // llama.cpp: /health; Ollama and OpenAI-style servers: /v1/models.
    ["/health", "/v1/models"].iter().any(|p| agent.get(format!("{url}{p}")).call().is_ok())
}

fn props_ctx(url: &str) -> Option<u32> {
    let v: serde_json::Value = ureq::get(format!("{url}/props")).call().ok()?.body_mut().read_json().ok()?;
    v["default_generation_settings"]["n_ctx"].as_u64().map(|n| n as u32)
}

pub fn start(cfg: &Config) -> Result<Server, String> {
    let url = cfg.url.clone().unwrap_or_else(|| {
        if cfg.backend == "ollama" { "http://127.0.0.1:11434" } else { "http://127.0.0.1:8080" }.into()
    });
    if cfg.backend != "llamacpp" && cfg.model.is_none() {
        return Err(format!("backend {} needs model = \"...\" in config", cfg.backend));
    }
    let model = cfg.model.clone().unwrap_or_else(|| "local".into());
    if healthy(&url) {
        // Config ctx wins (lets you compact early); else ask llama.cpp; else the minimum we plan for.
        let ctx = cfg.ctx.or_else(|| props_ctx(&url)).unwrap_or(cfg.min_ctx);
        let report = vec![format!("backend: {} at {url} (already running, not managed), ctx {ctx}", cfg.backend)];
        return Ok(Server { url, model, child: None, ctx, report });
    }
    if cfg.backend != "llamacpp" {
        return Err(format!("{} not reachable at {url}", cfg.backend));
    }

    let mut report = vec![];
    let (bin, accel) = gpu::find_llama_server(&cfg.llama_server)
        .ok_or("no llama-server found: put it on PATH or set llama_server = [\"/path\"] in config")?;
    report.push(format!("llama-server: {} ({accel:?})", bin.display()));
    if accel == gpu::Accel::Cpu {
        report.push("WARN: CPU-only build, generation will be slow".into());
    }

    let mut args: Vec<String> = vec![];
    let ctx = match &cfg.model {
        Some(m) => {
            let flag = if m.ends_with(".gguf") { "-m" } else { "-hf" };
            args.extend([flag.into(), m.clone()]);
            report.push(format!("model: {m} (from config)"));
            cfg.ctx.unwrap_or(cfg.min_ctx)
        }
        None => {
            let (total, used) = gpu::vram().ok_or("cannot read VRAM from /sys/class/drm; set model and ctx in config")?;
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
    let port = url.rsplit(':').next().and_then(|p| p.trim_end_matches('/').parse::<u16>().ok()).ok_or("url needs an explicit port")?;
    let slots = cache_dir().join("slots");
    std::fs::create_dir_all(&slots).map_err(|e| format!("{}: {e}", slots.display()))?;
    #[rustfmt::skip]
    args.extend([
        "-c", &ctx.to_string(), "-ngl", "999", "-fa", "on",
        "-ctk", &cfg.kv_type, "-ctv", &cfg.kv_type,
        "--cache-reuse", "256", "--jinja", "-np", "1",
        "--host", "127.0.0.1", "--port", &port.to_string(),
    ].map(String::from));
    args.extend(["--slot-save-path".into(), slots.display().to_string()]);

    let log_path = cache_dir().join("llama-server.log");
    let log = std::fs::File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let mut child = Command::new(&bin)
        .args(&args)
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
    report.push(format!("log: {}", log_path.display()));

    // First run downloads the GGUF, so allow a long wait.
    let t = Instant::now();
    while !healthy(&url) {
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("llama-server exited ({st}); see {}", log_path.display()));
        }
        if t.elapsed() > Duration::from_secs(1800) {
            let _ = child.kill();
            return Err(format!("llama-server not healthy after 30 min; see {}", log_path.display()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    report.push(format!("ready in {:.1}s", t.elapsed().as_secs_f64()));
    Ok(Server { url, model, child: Some(child), ctx, report })
}
