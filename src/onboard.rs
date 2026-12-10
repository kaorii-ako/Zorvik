use std::io::{self, Write};
use std::path::Path;

// All printed output goes through the shared design language (SHIP_PLAN.md §3).
use zorvik::style::{bad, bold, cyan, dim, green, ok, red, yellow};

fn banner() {
    println!();
    println!("{}", cyan("╭──────────────────────────────────────╮"));
    println!(
        "{}",
        cyan("│") + &bold("        Zorvik setup wizard          ") + &cyan("│")
    );
    println!(
        "{}",
        cyan("│") + &dim("   local coding agent · one command   ") + &cyan("│")
    );
    println!("{}", cyan("╰──────────────────────────────────────╯"));
    println!();
}

fn step(n: usize, total: usize, title: &str) {
    println!();
    println!("{}", bold(&format!("[{}/{}] {}", n, total, title)));
}

fn fmt_dl(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn run(global: &Path) -> Result<(), String> {
    banner();

    if global.exists() {
        print!(
            "Config already exists at {}. Overwrite? [y/N]: ",
            global.display()
        );
        io::stdout().flush().ok();
        let mut s = String::new();
        io::stdin().read_line(&mut s).ok();
        if !s.trim().eq_ignore_ascii_case("y") {
            println!("{}", dim("aborted; existing config kept."));
            return Ok(());
        }
    }

    step(1, 5, "Backend");
    println!(
        "  1) {} - run a model on this machine (recommended)",
        bold("Local (llama.cpp)")
    );
    println!(
        "  2) {} - connect to a running Ollama server",
        bold("Ollama")
    );
    println!(
        "  3) {} - connect to a remote API",
        bold("OpenAI-compatible")
    );
    let backend_choice = read_choice("Choice", 1, 1, 3);
    let (backend, url, model, api_key, ctx, kv_type, mode) = match backend_choice {
        2 => {
            let url = read_line("Ollama URL [http://127.0.0.1:11434]: ");
            let url = if url.is_empty() {
                "http://127.0.0.1:11434".into()
            } else {
                url
            };
            let model = loop {
                let m = read_line("Model name (e.g. qwen2.5-coder:7b): ");
                if !m.is_empty() {
                    break m;
                }
                println!("{}", yellow("model is required"));
            };
            (
                "ollama".to_string(),
                Some(url),
                Some(model),
                None,
                None,
                "q8_0".to_string(),
                read_mode(),
            )
        }
        3 => {
            let url = loop {
                let u = read_line("API base URL (e.g. https://api.openai.com/v1): ");
                if !u.is_empty() {
                    break u;
                }
                println!("{}", yellow("url is required"));
            };
            let model = loop {
                let m = read_line("Model name: ");
                if !m.is_empty() {
                    break m;
                }
                println!("{}", yellow("model is required"));
            };
            let key = read_line("API key (blank = none): ");
            let key = if key.is_empty() { None } else { Some(key) };
            (
                "openai".to_string(),
                Some(url),
                Some(model),
                key,
                None,
                "q8_0".to_string(),
                read_mode(),
            )
        }
        _ => onboard_local()?,
    };

    if backend == "llamacpp" {
        step(5, 5, "Save");
    }
    if let Some(parent) = global.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut body = String::new();
    body.push_str(&format!("backend = \"{}\"\n", backend));
    if let Some(u) = &url {
        body.push_str(&format!("url = \"{}\"\n", u));
    }
    if let Some(m) = &model {
        body.push_str(&format!("model = \"{}\"\n", m));
    }
    if let Some(k) = &api_key {
        body.push_str(&format!("api_key = \"{}\"\n", k));
    }
    if let Some(c) = ctx {
        body.push_str(&format!("ctx = {}\n", c));
    }
    body.push_str(&format!("kv_type = \"{}\"\n", kv_type));
    body.push_str(&format!("mode = \"{}\"\n", mode));
    body.push_str("headroom_mib = 1024\nmin_ctx = 32768\ncompact_at = 0.8\nmap_tokens = 1024\nmax_steps = 60\nclaude_import = true\n");
    std::fs::write(global, body).map_err(|e| format!("{}: {e}", global.display()))?;

    println!();
    println!("{}", ok(&format!("wrote {}", global.display())));

    if backend == "llamacpp" {
        match zorvik::gpu::find_llama_server(&[]) {
            Some((b, accel)) => println!("  llama-server: {} ({:?})", b.display(), accel),
            None => {
                println!(
                    "  {}",
                    yellow(
                        "llama-server not found. zorvik can install a prebuilt llama.cpp for you."
                    )
                );
                let go = read_line("Install llama.cpp now? [Y/n]: ");
                if go.is_empty() || go.eq_ignore_ascii_case("y") {
                    match crate::llama_install::install(true, None) {
                        Ok(b) => {
                            println!("  {}", ok(&format!("llama-server ready: {}", b.display())))
                        }
                        Err(e) => println!("  {}", yellow(&format!("install skipped: {e}"))),
                    }
                } else {
                    println!(
                        "  {}",
                        yellow(
                            "run `zorvik setup --install-llama` later, or set llama_server in config."
                        )
                    );
                }
            }
        }
        let dl = read_line("Download and verify the model now? [Y/n]: ");
        if dl.is_empty() || dl.eq_ignore_ascii_case("y") {
            println!(
                "{}",
                dim("Starting backend (first run may download several GB)...")
            );
            let root = std::env::current_dir().unwrap_or_default();
            match zorvik::config::load(&root) {
                Ok(cfg) => match zorvik::server::start(&cfg) {
                    Ok(srv) => {
                        for l in &srv.report {
                            println!("  {}", dim(l));
                        }
                        println!(
                            "{}",
                            ok(&format!(
                                "backend ready at {} (model: {}).",
                                srv.url, srv.model
                            ))
                        );
                    }
                    Err(e) => println!(
                        "{}\nCheck {} for details.",
                        bad(&format!("backend start failed: {e}")),
                        zorvik::config::cache_dir()
                            .join("llama-server.log")
                            .display()
                    ),
                },
                Err(e) => println!("{}", bad(&format!("could not reload config: {e}"))),
            }
        } else {
            println!(
                "{}",
                dim("Skipped. The model will download on first `zorvik` run.")
            );
        }
    } else {
        let u = url.as_deref().unwrap_or("");
        let healthy = ["/health", "/v1/models"].iter().any(|p| {
            ureq::get(format!("{}{}", u.trim_end_matches('/'), p))
                .call()
                .is_ok()
        });
        if healthy {
            println!("{}", ok(&format!("connection OK: {u}")));
        } else {
            println!(
                "{}",
                yellow(&format!(
                    "WARN: could not reach {u}. Check URL/credentials; zorvik will retry on run."
                ))
            );
        }
    }

    println!();
    println!("{}", cyan("╭─ Summary ─────────────────────────────╮"));
    println!("{} {}", cyan("│"), bold(&format!("backend: {}", backend)));
    if let Some(m) = &model {
        println!("{} model:   {}", cyan("│"), m);
    }
    if let Some(u) = &url {
        println!("{} url:     {}", cyan("│"), u);
    }
    println!("{} mode:    {}", cyan("│"), mode);
    println!("{} config:  {}", cyan("│"), global.display());
    println!("{}", cyan("╰──────────────────────────────────────╯"));
    println!();
    println!(
        "{}",
        dim("Run `zorvik` to start. Edit config anytime. /help inside the app.")
    );
    Ok(())
}

#[allow(clippy::type_complexity)]
fn onboard_local() -> Result<
    (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<u32>,
        String,
        String,
    ),
    String,
> {
    step(2, 5, "GPU");
    match zorvik::gpu::vram() {
        Some((total, used)) => {
            let free = total.saturating_sub(used) >> 20;
            let total = total >> 20;
            println!(
                "  VRAM: {} MiB free / {} MiB total",
                bold(&free.to_string()),
                total
            );
        }
        None => println!(
            "  {}",
            dim("No GPU VRAM detected (CPU-only or unsupported).")
        ),
    }

    step(3, 5, "Model");
    println!(
        "  1) {} - recommended for your hardware",
        bold("Auto-pick best model")
    );
    println!(
        "  2) {} - browse HuggingFace GGUFs",
        bold("Search HuggingFace")
    );
    println!(
        "  3) {} - org/repo or org/repo:quant",
        bold("Enter model id manually")
    );
    let mc = read_choice("Choice", 1, 1, 3);
    let (model, ctx) = match mc {
        1 => match zorvik::gpu::vram() {
            Some((total, used)) => {
                let free = total.saturating_sub(used) >> 20;
                match zorvik::pick::pick(free, 1024, "q8_0", 32768, None) {
                    Some(c) => {
                        println!(
                            "  {}",
                            ok(&format!("selected {} (ctx {})", c.model.name, c.ctx))
                        );
                        println!(
                            "    {}",
                            dim(&format!("weights ~{} MiB · {}", c.model.weights_mib, c.why))
                        );
                        (Some(c.model.hf.to_string()), Some(c.ctx))
                    }
                    None => {
                        println!("  {}", yellow("Nothing fits; defaulting to Qwen3-4B."));
                        (
                            Some("unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M".into()),
                            Some(32768),
                        )
                    }
                }
            }
            None => {
                println!("  {}", dim("No VRAM info; defaulting to Qwen3-4B."));
                (
                    Some("unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M".into()),
                    Some(32768),
                )
            }
        },
        2 => hf_pick()?,
        _ => {
            let m = loop {
                let s = read_line("Model id: ");
                if !s.is_empty() {
                    break s;
                }
                println!("{}", yellow("required"));
            };
            let ctx_str = read_line("Context size (blank = auto): ");
            let ctx = ctx_str.parse::<u32>().ok();
            (Some(m), ctx)
        }
    };

    let ctx_str = if ctx.is_none() {
        let s = read_line("Context size (blank = auto): ");
        s.parse::<u32>().ok()
    } else {
        ctx
    };
    step(4, 5, "Options");
    let kv = {
        let s = read_line("KV cache type [q8_0]: ");
        if s.is_empty() { "q8_0".into() } else { s }
    };
    let mode = read_mode();
    Ok((
        "llamacpp".to_string(),
        Some("http://127.0.0.1:8080".to_string()),
        model,
        None,
        ctx_str,
        kv,
        mode,
    ))
}

fn hf_pick() -> Result<(Option<String>, Option<u32>), String> {
    loop {
        let q = read_line("Search HuggingFace (blank to cancel): ");
        if q.is_empty() {
            return Ok((None, None));
        }
        print!("{}", dim("searching… "));
        io::stdout().flush().ok();
        match hf_search(&q) {
            Ok(results) if results.is_empty() => {
                println!();
                println!("{}", yellow("No results."));
                continue;
            }
            Ok(results) => {
                println!("{}", green(&format!("{} results", results.len())));
                println!();
                for (i, (id, dl)) in results.iter().enumerate() {
                    println!(
                        "  {}) {:<48} {}",
                        i + 1,
                        id,
                        dim(&format!("({} downloads)", fmt_dl(*dl)))
                    );
                }
                println!("  0) {}", dim("New search"));
                let n = read_choice("Pick", 1, 0, results.len());
                if n == 0 {
                    continue;
                }
                let id = results[n - 1].0.clone();
                let files = hf_files(&id);
                let ggufs: Vec<(String, u64)> = files;
                let tag = if ggufs.is_empty() {
                    read_line("Quantization tag (blank = default): ")
                } else {
                    println!();
                    println!("  {}", bold("GGUF files:"));
                    for (i, (f, sz)) in ggufs.iter().enumerate() {
                        let mb = sz / (1024 * 1024);
                        println!("  {}) {:<48} {}", i + 1, f, dim(&format!("({} MiB)", mb)));
                    }
                    let choice = read_line("Pick file number, quant tag (e.g. Q4_K_M), or blank: ");
                    if choice.is_empty() {
                        String::new()
                    } else if let Ok(i) = choice.parse::<usize>() {
                        if i >= 1 && i <= ggufs.len() {
                            derive_quant(&ggufs[i - 1].0).unwrap_or_default()
                        } else {
                            choice
                        }
                    } else {
                        choice
                    }
                };
                let model = if tag.is_empty() {
                    id
                } else {
                    format!("{}:{}", id, tag)
                };
                println!("{}", ok(&format!("selected {}", model)));
                return Ok((Some(model), None));
            }
            Err(e) => {
                println!();
                println!("{}", red(&format!("search failed: {e}")));
                continue;
            }
        }
    }
}

fn derive_quant(filename: &str) -> Option<String> {
    let base = filename.strip_suffix(".gguf")?;
    let last = base.rsplit('-').next()?;
    if last.chars().any(|c| c.is_ascii_digit()) {
        Some(last.to_string())
    } else {
        None
    }
}

pub fn search(query: &str) -> Result<Vec<(String, u64)>, String> {
    hf_search(query)
}

fn hf_search(query: &str) -> Result<Vec<(String, u64)>, String> {
    let q = query.replace(' ', "+");
    let url = format!(
        "https://huggingface.co/api/models?search={}&filter=gguf&sort=downloads&direction=-1&limit=20",
        q
    );
    let mut resp = ureq::get(&url).call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    let arr = v.as_array().ok_or("bad response")?;
    let mut out = Vec::new();
    for m in arr {
        let id = m
            .get("id")
            .or(m.get("_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let downloads = m.get("downloads").and_then(|x| x.as_u64()).unwrap_or(0);
        out.push((id, downloads));
    }
    Ok(out)
}

fn hf_files(id: &str) -> Vec<(String, u64)> {
    let url = format!("https://huggingface.co/api/models/{}", id);
    let Ok(mut resp) = ureq::get(&url).call() else {
        return vec![];
    };
    let Ok(v) = resp.body_mut().read_json::<serde_json::Value>() else {
        return vec![];
    };
    v.get("siblings")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let name = f.get("rfilename").and_then(|x| x.as_str())?;
                    if !name.ends_with(".gguf") {
                        return None;
                    }
                    let size = f.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
                    Some((name.to_string(), size))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_line(prompt: &str) -> String {
    print!("{}", prompt);
    io::stdout().flush().ok();
    let mut s = String::new();
    io::stdin().read_line(&mut s).ok();
    s.trim().to_string()
}

fn read_choice(prompt: &str, default: usize, min: usize, max: usize) -> usize {
    loop {
        let s = read_line(&format!("{} [{}]: ", prompt, default));
        if s.is_empty() {
            return default;
        }
        if let Ok(n) = s.parse::<usize>()
            && n >= min
            && n <= max
        {
            return n;
        }
        println!("{}", yellow(&format!("please enter {}..{}", min, max)));
    }
}

fn read_mode() -> String {
    let s = read_line("Permission mode (ask/reads/auto) [reads]: ");
    if s.is_empty() { "reads".into() } else { s }
}
