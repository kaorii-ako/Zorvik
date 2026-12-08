use std::io::{self, Write};
use std::path::Path;

pub fn run(global: &Path) -> Result<(), String> {
    println!("\n=== Zorvik setup ===\n");
    println!("Backend:");
    println!("  1) Local (llama.cpp) - run a model on this machine (recommended)");
    println!("  2) Ollama - connect to a running Ollama server");
    println!("  3) OpenAI-compatible - connect to a remote API");
    let backend_choice = read_choice("Choice", 1, 1, 3);
    let (backend, url, model, api_key, ctx, kv_type, mode) = match backend_choice {
        2 => {
            let url = read_line("Ollama URL [http://127.0.0.1:11434]: ");
            let url = if url.is_empty() { "http://127.0.0.1:11434".into() } else { url };
            let model = loop {
                let m = read_line("Model name (e.g. qwen2.5-coder:7b): ");
                if !m.is_empty() { break m; }
                println!("model is required");
            };
            ("ollama".to_string(), Some(url), Some(model), None, None, "q8_0".to_string(), read_mode())
        }
        3 => {
            let url = loop {
                let u = read_line("API base URL (e.g. https://api.openai.com/v1): ");
                if !u.is_empty() { break u; }
                println!("url is required");
            };
            let model = loop {
                let m = read_line("Model name: ");
                if !m.is_empty() { break m; }
                println!("model is required");
            };
            let key = read_line("API key (blank = none): ");
            let key = if key.is_empty() { None } else { Some(key) };
            ("openai".to_string(), Some(url), Some(model), key, None, "q8_0".to_string(), read_mode())
        }
        _ => onboard_local()?,
    };

    // write config
    if let Some(parent) = global.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    let mut body = String::new();
    body.push_str(&format!("backend = \"{}\"\n", backend));
    if let Some(u) = &url { body.push_str(&format!("url = \"{}\"\n", u)); }
    if let Some(m) = &model { body.push_str(&format!("model = \"{}\"\n", m)); }
    if let Some(k) = &api_key { body.push_str(&format!("api_key = \"{}\"\n", k)); }
    if let Some(c) = ctx { body.push_str(&format!("ctx = {}\n", c)); }
    body.push_str(&format!("kv_type = \"{}\"\n", kv_type));
    body.push_str(&format!("mode = \"{}\"\n", mode));
    body.push_str("headroom_mib = 1024\nmin_ctx = 32768\ncompact_at = 0.8\nmap_tokens = 1024\nmax_steps = 60\nclaude_import = true\n");
    std::fs::write(global, body).map_err(|e| format!("{}: {e}", global.display()))?;

    println!("\nWrote {}", global.display());
    // check llama-server if local
    if backend == "llamacpp" {
        match zorvik::gpu::find_llama_server(&[]) {
            Some((b, accel)) => println!("llama-server: {} ({:?})", b.display(), accel),
            None => println!("WARN: llama-server not found on PATH. Install llama.cpp or set llama_server in config."),
        }
    }
    println!("Run `zorvik` to start. Edit {} anytime.", global.display());
    Ok(())
}

fn onboard_local() -> Result<(String, Option<String>, Option<String>, Option<String>, Option<u32>, String, String), String> {
    // GPU info
    match zorvik::gpu::vram() {
        Some((total, used)) => {
            let free = total.saturating_sub(used) >> 20;
            let total = total >> 20;
            println!("GPU VRAM: {} MiB free / {} MiB total", free, total);
        }
        None => println!("No GPU VRAM detected (CPU-only or unsupported)."),
    }

    println!("\nModel:");
    println!("  1) Auto-pick best model for your hardware (recommended)");
    println!("  2) Search HuggingFace for a GGUF model");
    println!("  3) Enter a model id manually (org/repo or org/repo:quant)");
    let mc = read_choice("Choice", 1, 1, 3);
    let (model, ctx) = match mc {
        1 => {
            match zorvik::gpu::vram() {
                Some((total, used)) => {
                    let free = total.saturating_sub(used) >> 20;
                    match zorvik::pick::pick(free, 1024, "q8_0", 32768, None) {
                        Some(c) => {
                            println!("Selected: {} (ctx {})", c.model.name, c.ctx);
                            println!("  {}", c.why);
                            (Some(c.model.hf.to_string()), Some(c.ctx))
                        }
                        None => {
                            println!("Nothing fits; defaulting to Qwen3-4B.");
                            (Some("unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M".into()), Some(32768))
                        }
                    }
                }
                None => {
                    println!("No VRAM info; defaulting to Qwen3-4B.");
                    (Some("unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M".into()), Some(32768))
                }
            }
        }
        2 => hf_pick()?,
        _ => {
            let m = loop {
                let s = read_line("Model id: ");
                if !s.is_empty() { break s; }
                println!("required");
            };
            let ctx_str = read_line("Context size (blank = auto): ");
            let ctx = ctx_str.parse::<u32>().ok();
            (Some(m), ctx)
        }
    };

    let ctx_str = if ctx.is_none() {
        let s = read_line("Context size (blank = auto): ");
        s.parse::<u32>().ok()
    } else { ctx };
    let kv = {
        let s = read_line("KV cache type [q8_0]: ");
        if s.is_empty() { "q8_0".into() } else { s }
    };
    let mode = read_mode();
    Ok(("llamacpp".to_string(), Some("http://127.0.0.1:8080".to_string()), model, None, ctx_str, kv, mode))
}

fn hf_pick() -> Result<(Option<String>, Option<u32>), String> {
    loop {
        let q = read_line("Search HuggingFace (e.g. 'qwen coding gguf'): ");
        if q.is_empty() { return Ok((None, None)); }
        match hf_search(&q) {
            Ok(results) if results.is_empty() => { println!("No results."); continue; }
            Ok(results) => {
                println!("\nResults:");
                for (i, (id, dl)) in results.iter().enumerate() {
                    println!("  {}) {}  ({} downloads)", i + 1, id, dl);
                }
                println!("  0) New search");
                let n = read_choice("Pick", 1, 0, results.len());
                if n == 0 { continue; }
                let id = results[n - 1].0.clone();
                let files = hf_files(&id);
                let ggufs: Vec<&String> = files.iter().filter(|f| f.ends_with(".gguf")).collect();
                let tag = if ggufs.is_empty() {
                    read_line("Quantization tag (blank = default): ")
                } else {
                    println!("\nGGUF files:");
                    for (i, f) in ggufs.iter().enumerate() { println!("  {}) {}", i + 1, f); }
                    let choice = read_line("Pick file number, or type a quant tag (e.g. Q4_K_M), or blank: ");
                    if choice.is_empty() {
                        String::new()
                    } else if let Ok(i) = choice.parse::<usize>() {
                        if i >= 1 && i <= ggufs.len() {
                            // derive quant tag from filename: part after last '-' before .gguf, if looks like quant
                            let f = ggufs[i - 1];
                            derive_quant(f).unwrap_or_default()
                        } else {
                            choice
                        }
                    } else {
                        choice
                    }
                };
                let model = if tag.is_empty() { id } else { format!("{}:{}", id, tag) };
                println!("Selected model: {}", model);
                return Ok((Some(model), None));
            }
            Err(e) => { println!("search failed: {}", e); continue; }
        }
    }
}

fn derive_quant(filename: &str) -> Option<String> {
    let base = filename.strip_suffix(".gguf")?;
    // quant tag is usually the last hyphen-separated token like Q4_K_M
    let last = base.rsplit('-').next()?;
    if last.chars().any(|c| c.is_ascii_digit()) { Some(last.to_string()) } else { None }
}

pub fn search(query: &str) -> Result<Vec<(String, u64)>, String> {
    hf_search(query)
}

fn hf_search(query: &str) -> Result<Vec<(String, u64)>, String> {
    let q = query.replace(' ', "+");
    let url = format!("https://huggingface.co/api/models?search={}&filter=gguf&sort=downloads&direction=-1&limit=20", q);
    let mut resp = ureq::get(&url).call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    let arr = v.as_array().ok_or("bad response")?;
    let mut out = Vec::new();
    for m in arr {
        let id = m.get("id").or(m.get("_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
        if id.is_empty() { continue; }
        let downloads = m.get("downloads").and_then(|x| x.as_u64()).unwrap_or(0);
        out.push((id, downloads));
    }
    Ok(out)
}

fn hf_files(id: &str) -> Vec<String> {
    let url = format!("https://huggingface.co/api/models/{}", id);
    let Ok(mut resp) = ureq::get(&url).call() else { return vec![]; };
    let Ok(v) = resp.body_mut().read_json::<serde_json::Value>() else { return vec![]; };
    v.get("siblings").and_then(|s| s.as_array()).map(|arr| {
        arr.iter().filter_map(|f| f.get("rfilename").and_then(|x| x.as_str())).filter(|n| n.ends_with(".gguf")).map(String::from).collect()
    }).unwrap_or_default()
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
        if s.is_empty() { return default; }
        if let Ok(n) = s.parse::<usize>() {
            if n >= min && n <= max { return n; }
        }
        println!("please enter {}..{}", min, max);
    }
}

fn read_mode() -> String {
    let s = read_line("Permission mode (ask/reads/auto) [reads]: ");
    if s.is_empty() { "reads".into() } else { s }
}
