//! Model download with resume, size/sha checks and progress events (SHIP_PLAN P4).
//!
//! `org/repo:quant` specs resolve to files in `~/.cache/zorvik/models/<repo>/`.
//! Downloads use a `.part` file and a `Range` header so an interrupted download
//! resumes instead of restarting. Pure helpers are unit-tested.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::cache_dir;

/// Events the UI shows while the model is fetched and loaded.
#[derive(Debug, Clone)]
pub enum Progress {
    /// A phase boundary: "download", "load", "ready".
    Stage(&'static str),
    /// Bytes of one file: done/total, speed and ETA in bytes/s and seconds.
    Dl {
        done: u64,
        total: u64,
        speed: u64,
        eta: u64,
    },
    /// A line from the llama-server log (last useful line while loading).
    Log(String),
}

pub type Notify<'a> = &'a (dyn Fn(Progress) + Sync + 'a);

/// `org/repo:quant` -> (repo, quant). `org/repo` -> (repo, None).
pub fn parse_spec(spec: &str) -> Option<(&str, Option<&str>)> {
    let spec = spec.strip_prefix("hf://").unwrap_or(spec);
    // Local paths are not specs.
    if spec.starts_with('/') || spec.starts_with('.') || spec.starts_with('~') {
        return None;
    }
    match spec.split_once(':') {
        Some((r, q)) if !r.is_empty() && !q.is_empty() && r.contains('/') => Some((r, Some(q))),
        Some(_) => None,
        None if spec.contains('/') => Some((spec, None)),
        None => None,
    }
}

/// Cache dir for one repo.
pub fn model_dir(repo: &str) -> PathBuf {
    cache_dir().join("models").join(repo.replace('/', "__"))
}

/// A file offered by the HF tree API.
#[derive(Debug, Clone)]
pub struct HfFile {
    pub name: String,
    pub size: u64,
    /// `lfs.oid` when HF reports it; used for the sha256 check.
    pub sha256: Option<String>,
}

/// Pick the files for a quant: name must contain the quant (case-insensitive).
/// No quant -> every .gguf, so multi-part GGUFs all come along.
pub fn pick_files(files: &[HfFile], quant: Option<&str>) -> Vec<HfFile> {
    let mut v: Vec<HfFile> = match quant {
        Some(q) => {
            let q = q.to_ascii_lowercase();
            files
                .iter()
                .filter(|f| f.name.to_ascii_lowercase().contains(&q))
                .cloned()
                .collect()
        }
        None => files
            .iter()
            .filter(|f| f.name.ends_with(".gguf"))
            .cloned()
            .collect(),
    };
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// First file of a set: multi-part GGUFs sort so `-00001-of-0000N` comes first;
/// llama-server finds the sibling parts next to it.
pub fn first_part(files: &[HfFile]) -> Option<&HfFile> {
    files.first()
}

/// Whole seconds until `total` at `speed` bytes/s; `u64::MAX` when unknown.
pub fn eta(done: u64, total: u64, speed: f64) -> u64 {
    if speed <= 0.0 || total <= done {
        return u64::MAX;
    }
    (((total - done) as f64) / speed) as u64
}

/// `62 MB/s`, `1.2 GB/s`, `480 KB/s`.
pub fn rate(bps: f64) -> String {
    if bps >= 1e9 {
        format!("{:.1} GB/s", bps / 1e9)
    } else if bps >= 1e6 {
        format!("{:.0} MB/s", bps / 1e6)
    } else if bps >= 1e3 {
        format!("{:.0} KB/s", bps / 1e3)
    } else {
        format!("{bps:.0} B/s")
    }
}

/// HF base URL; overridable for tests (`ZORVIK_HF_BASE=http://127.0.0.1:8080`).
pub fn base() -> String {
    std::env::var("ZORVIK_HF_BASE").unwrap_or_else(|_| "https://huggingface.co".into())
}

/// Fetch the file list (with sizes and sha256) for a repo.
pub fn hf_tree(repo: &str) -> Result<Vec<HfFile>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_per_call(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(format!("{}/api/models/{repo}?blobs=true", base()))
        .header("User-Agent", "zorvik")
        .call()
        .map_err(|e| format!("{} unreachable: {e}", base()))?;
    let mut body = String::new();
    resp.body_mut()
        .as_reader()
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let sibs = v["siblings"].as_array().ok_or("bad HF response")?;
    Ok(sibs
        .iter()
        .filter_map(|f| {
            let name = f["rfilename"].as_str()?.to_string();
            if !name.ends_with(".gguf") {
                return None;
            }
            Some(HfFile {
                name,
                size: f["size"].as_u64().unwrap_or(0),
                sha256: f["lfs"]["oid"].as_str().map(String::from),
            })
        })
        .collect())
}

/// A complete local copy of `repo:quant`, or None.
pub fn local_files(repo: &str, quant: Option<&str>) -> Vec<PathBuf> {
    let dir = model_dir(repo);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let q = quant.map(|q| q.to_ascii_lowercase());
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "gguf"))
        .filter(|p| match &q {
            None => true,
            Some(q) => p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().contains(q.as_str())),
        })
        .collect();
    v.sort();
    v
}

pub fn sha256_hex(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut r = std::io::BufReader::new(f);
    loop {
        let n = r.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
/// Download one file with resume. `cancel` leaves the `.part` for the next run.
fn fetch_one(
    repo: &str,
    f: &HfFile,
    cancel: &AtomicBool,
    notify: Notify<'_>,
) -> Result<PathBuf, String> {
    let dir = model_dir(repo);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(&f.name);
    if dest.is_file() {
        if let (Some(want), Some(got)) = (&f.sha256, sha256_hex(&dest)) {
            if want == &got {
                return Ok(dest);
            }
            std::fs::remove_file(&dest).ok();
        } else if f.size == 0
            || std::fs::metadata(&dest)
                .map(|m| m.len())
                .is_ok_and(|l| l == f.size)
        {
            return Ok(dest);
        } else {
            std::fs::remove_file(&dest).ok();
        }
    }
    let part = dir.join(format!("{}.part", f.name));
    let agent = ureq::Agent::config_builder()
        .timeout_per_read(Some(Duration::from_secs(120)))
        .build()
        .new_agent();
    let mut pos = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let url = format!("{}/{repo}/resolve/main/{}", base(), f.name);
    let mut req = agent.get(&url).header("User-Agent", "zorvik");
    if pos > 0 {
        req = req.header("Range", &format!("bytes={pos}-"));
    }
    let mut resp = match req.call() {
        Ok(r) => r,
        Err(e) if pos > 0 => {
            // Resume rejected (or network gone): start over only if the file
            // is truly gone; otherwise tell the user to retry.
            return Err(format!(
                "resume failed, keeping {} bytes: {e}",
                part.display()
            ));
        }
        Err(e) => return Err(e.to_string()),
    };
    // 206 = partial (resumed), 200 = server ignored Range.
    let resumed = resp.status() == 206;
    if !resumed {
        pos = 0;
    }
    let total = if resumed {
        f.size.max(pos)
    } else {
        resp.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(f.size)
    };
    let mut src = resp.body_mut().as_reader();
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1 << 20];
    let t0 = Instant::now();
    let mut last = t0;
    let mut done = pos;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(out);
            return Err("cancelled".into());
        }
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                done += n as u64;
                let now = Instant::now();
                if now.duration_since(last) >= Duration::from_millis(200) {
                    last = now;
                    let secs = now.duration_since(t0).as_secs_f64().max(0.001);
                    let speed = ((done - pos) as f64) / secs;
                    notify(Progress::Dl {
                        done,
                        total,
                        speed: speed as u64,
                        eta: eta(done, total, speed),
                    });
                }
            }
            Err(e) => {
                drop(out);
                return Err(format!(
                    "read failed at {} bytes, keeping .part: {e}",
                    part.display()
                ));
            }
        }
    }
    drop(out);
    if f.size > 0 && done != f.size {
        // Truncated (connection dropped): keep the .part so the next run resumes.
        return Err(format!(
            "{}: expected {} bytes, got {done}; kept {} for resume",
            f.name,
            f.size,
            part.display()
        ));
    }
    if let Some(want) = &f.sha256 {
        match sha256_hex(&part) {
            Some(got) if &got == want => {}
            other => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: sha256 mismatch ({other:?} != {want})", f.name));
            }
        }
    }
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Make sure `org/repo:quant` exists locally; returns the first GGUF to pass
/// to `llama-server -m`. Existing complete files skip the network.
pub fn ensure(
    spec: &str,
    cancel: &AtomicBool,
    notify: Notify<'_>,
) -> Result<Option<PathBuf>, String> {
    let Some((repo, quant)) = parse_spec(spec) else {
        return Ok(None); // a path or something else; caller passes it through
    };
    if let Some(first) = local_files(repo, quant).first() {
        return Ok(Some(first.clone()));
    }
    notify(Progress::Stage("download"));
    let files = hf_tree(repo)?;
    let picked = pick_files(&files, quant);
    if picked.is_empty() {
        return Err(format!(
            "no .gguf file for `{}` in {repo}{} (check the quant tag)",
            spec,
            quant.map_or(String::new(), |q| format!(":{q}"))
        ));
    }
    let total: u64 = picked.iter().map(|f| f.size).sum();
    let mut first: Option<PathBuf> = None;
    for f in &picked {
        let p = fetch_one(repo, f, cancel, notify)?;
        if first.is_none() {
            first = Some(p.clone());
        }
    }
    let _ = total;
    notify(Progress::Stage("load"));
    Ok(first)
}

/// Progress that prints one plain line to stderr, throttled.
pub fn stderr_notify() -> impl Fn(Progress) + Sync {
    let last = Mutex::new(Instant::now());
    move |p| match p {
        Progress::Stage(s) => eprintln!("[zorvik] {s}"),
        Progress::Dl {
            done,
            total,
            speed,
            eta,
        } => {
            let mut g = last.lock().unwrap();
            if g.elapsed() < Duration::from_millis(500) {
                return;
            }
            *g = Instant::now();
            let left = if eta == u64::MAX {
                "?".into()
            } else {
                format!("{}m left", eta / 60)
            };
            eprint!(
                "\r[zorvik] {:.1} / {:.1} GB  {}  {left}   ",
                done as f64 / 1e9,
                total as f64 / 1e9,
                rate(speed as f64)
            );
            let _ = std::io::stderr().flush();
        }
        Progress::Log(l) => eprintln!("[zorvik] {l}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_specs() {
        assert_eq!(
            parse_spec("unsloth/Qwen4-35B-A3B-GGUF:Q4_K_M"),
            Some(("unsloth/Qwen4-35B-A3B-GGUF", Some("Q4_K_M")))
        );
        assert_eq!(
            parse_spec("ggml-org/gemma-3-4b-it-GGUF"),
            Some(("ggml-org/gemma-3-4b-it-GGUF", None))
        );
        assert_eq!(parse_spec("/home/u/model.gguf"), None);
        assert_eq!(parse_spec("local"), None);
        assert_eq!(parse_spec("hf://a/b:C"), Some(("a/b", Some("C"))));
    }

    #[test]
    fn eta_and_rate() {
        assert_eq!(eta(0, 100, 10.0), 10);
        assert_eq!(eta(100, 100, 10.0), u64::MAX);
        assert_eq!(eta(0, 100, 0.0), u64::MAX);
        assert_eq!(rate(62e6), "62 MB/s");
        assert_eq!(rate(1.2e9), "1.2 GB/s");
        assert_eq!(rate(480e3), "480 KB/s");
    }

    #[test]
    fn picks_quant_files_including_parts() {
        let files = vec![
            HfFile {
                name: "q4_k_m/model-00001-of-00002.gguf".into(),
                size: 5,
                sha256: None,
            },
            HfFile {
                name: "q4_k_m/model-00002-of-00002.gguf".into(),
                size: 5,
                sha256: None,
            },
            HfFile {
                name: "q8_0/model.gguf".into(),
                size: 9,
                sha256: None,
            },
        ];
        let got = pick_files(&files, Some("Q4_K_M"));
        assert_eq!(got.len(), 2);
        assert_eq!(
            first_part(&got).unwrap().name,
            "q4_k_m/model-00001-of-00002.gguf"
        );
    }

    #[test]
    fn model_dir_is_per_repo() {
        let d = model_dir("org/repo");
        assert!(d.ends_with("models/org__repo"));
    }
}
