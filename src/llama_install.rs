//! `zorvik setup --install-llama`: download a prebuilt llama.cpp release and make it findable.
//!
//! Asset names are read from the GitHub release API — never guessed. The build
//! number below is pinned and verified against `tests/fixtures/llamacpp-b13132-assets.json`.
//! See SHIP_PLAN.md P3.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use zorvik::config;

/// Pinned known-good llama.cpp build. Assets follow `llama-<build>-bin-ubuntu-<variant>-x64.tar.gz`.
pub const PINNED_BUILD: &str = "b13132";
const RELEASE_TAG: &str = "b13132";
const API_ASSETS: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases/tags/b13132";

/// What the machine looks like, as far as llama.cpp builds care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hw {
    Rocm,
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

/// An asset offered by the release, with its size in bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub name: String,
    pub size: u64,
}

/// Pick the best asset for the hardware. Pure: tests feed it saved asset lists.
///
/// Linux priority: ROCm (`/dev/kfd`) > CUDA (highest cuda variant present) > Vulkan > CPU, x64 or arm64.
/// macOS: the single Metal build per arch.
pub fn pick_asset(assets: &[Asset], hw: Hw, os: &str, arch: &str) -> Option<Asset> {
    let a = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let named = |n: &str| assets.iter().find(|x| x.name.ends_with(n)).cloned();
    if os == "macos" {
        return named(&format!("-bin-macos-{a}.tar.gz"));
    }
    if os != "linux" {
        return None;
    }
    let find = |tail: &str| named(&format!("-ubuntu-{tail}.tar.gz"));
    let vulkan = || find(&format!("vulkan-{a}")).or_else(|| find(a));
    let gpu = |kind: &str| {
        assets
            .iter()
            .filter(|x| {
                !x.name.starts_with("cudart")
                    && x.name.contains(&format!("-ubuntu-{kind}-"))
                    && x.name.ends_with(&format!("-{a}.tar.gz"))
            })
            .max_by(|x, y| {
                let ver = |n: &str| {
                    n.split(&format!("-{kind}-"))
                        .nth(1)
                        .and_then(|v| v.split('-').next())
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.0)
                };
                ver(&x.name).total_cmp(&ver(&y.name))
            })
            .cloned()
    };
    match hw {
        Hw::Rocm => gpu("rocm").or_else(vulkan),
        Hw::Cuda => gpu("cuda").or_else(vulkan),
        Hw::Vulkan => vulkan(),
        Hw::Cpu | Hw::Metal => find(a),
    }
}

/// Detect hardware the same way llama.cpp builds would care.
pub fn detect_hw() -> Hw {
    if cfg!(target_os = "macos") {
        return Hw::Metal;
    }
    if Path::new("/dev/kfd").exists() {
        return Hw::Rocm;
    }
    if std::process::Command::new("nvidia-smi")
        .arg("-L")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Hw::Cuda;
    }
    Hw::Vulkan
}

/// `~/.local/share/zorvik/llama.cpp/<build>/`
pub fn install_dir(build: &str) -> PathBuf {
    config::data_dir().join("llama.cpp").join(build)
}

/// Fetch the pinned release's asset list from GitHub.
pub fn release_assets() -> Result<Vec<Asset>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_per_call(Some(std::time::Duration::from_secs(20)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(API_ASSETS)
        .header("User-Agent", "zorvik")
        .call()
        .map_err(|e| format!("github api: {e}"))?;
    let mut body = String::new();
    resp.body_mut()
        .as_reader()
        .read_to_string(&mut body)
        .map_err(|e| format!("github api: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("github api: {e}"))?;
    let assets = v["assets"]
        .as_array()
        .ok_or_else(|| "github returned no assets".to_string())?
        .iter()
        .filter_map(|a| {
            Some(Asset {
                name: a["name"].as_str()?.to_string(),
                size: a["size"].as_u64().unwrap_or(0),
            })
        })
        .collect();
    Ok(assets)
}

/// Full install: pick, ask, download, extract, verify. Returns the llama-server path.
pub fn install(assume_yes: bool, force_hw: Option<Hw>) -> Result<PathBuf, String> {
    let hw = force_hw.unwrap_or_else(detect_hw);
    let assets = release_assets()?;
    let Some(asset) = pick_asset(&assets, hw, std::env::consts::OS, std::env::consts::ARCH) else {
        return Err(
            "no prebuilt llama.cpp matches this machine (arch or variant).\n\
             Build from source: https://github.com/ggml-org/llama.cpp/blob/master/docs/build.md\n\
             Or use Ollama instead: https://ollama.com (pick Ollama in `zorvik setup`)"
                .into(),
        );
    };
    let dir = install_dir(PINNED_BUILD);
    let bin = dir.join("llama-server");
    if bin.exists() {
        println!("already installed: {}", dir.display());
        return Ok(bin);
    }
    let size = if asset.size >= 1_000_000_000 {
        format!("{:.1} GB", asset.size as f64 / 1e9)
    } else {
        format!("{} MB", asset.size / 1_000_000)
    };
    println!(
        "Download llama.cpp {} ({:?} build, {})\n  to {}\n  from github.com/ggml-org/llama.cpp",
        PINNED_BUILD,
        hw,
        size,
        dir.display()
    );
    if !assume_yes {
        print!("Proceed? [Y/n]: ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !answer.trim().is_empty() && !answer.trim().eq_ignore_ascii_case("y") {
            return Err("cancelled".into());
        }
    }
    let url = format!(
        "https://github.com/ggml-org/llama.cpp/releases/download/{RELEASE_TAG}/{}",
        asset.name
    );
    let tmp = std::env::temp_dir().join(format!("zorvik-llama-{}.tar.gz", PINNED_BUILD));
    download(&url, &tmp, asset.size)?;
    // Stage next to the final location: same filesystem, so the final move is a rename.
    let parent = dir.parent().unwrap_or(Path::new("."));
    let stage = parent.join(format!(".staging-{}", PINNED_BUILD));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    extract_tar_gz(&tmp, &stage)?;
    let _ = std::fs::remove_file(&tmp);
    // Tarballs have a single top-level dir; flatten it.
    let root = {
        let mut entries: Vec<_> = std::fs::read_dir(&stage)
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        if entries.len() == 1 && entries[0].path().is_dir() {
            entries.remove(0).path()
        } else {
            stage.clone()
        }
    };
    let bin = root.join("llama-server");
    if !bin.exists() {
        let _ = std::fs::remove_dir_all(&stage);
        return Err("archive did not contain llama-server".into());
    }
    // Verify before installing: --version plus the real backend probe.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).ok();
    }
    let ver = std::process::Command::new(&bin).arg("--version").output();
    let probe = zorvik::gpu::probe(&bin);
    if !matches!(&ver, Ok(o) if o.status.success()) || probe.is_none() {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(format!(
            "llama-server failed to run after install ({:?}).\n\
             Try the CPU build: `zorvik setup --install-llama --cpu`,\n\
             or build from source.",
            probe
        ));
    }
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&dir).ok();
    if root == stage {
        std::fs::rename(&stage, &dir).map_err(|e| format!("move into place: {e}"))?;
    } else {
        std::fs::rename(&root, &dir).map_err(|e| format!("move into place: {e}"))?;
        let _ = std::fs::remove_dir_all(&stage);
    }
    println!(
        "installed {} ({:?})",
        dir.display(),
        probe.unwrap_or(zorvik::gpu::Accel::Cpu)
    );
    Ok(dir.join("llama-server"))
}

fn download(url: &str, dest: &Path, total: u64) -> Result<(), String> {
    let agent = ureq::Agent::config_builder()
        .timeout_per_call(Some(std::time::Duration::from_secs(600)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(url)
        .header("User-Agent", "zorvik")
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut src = resp.body_mut().as_reader();
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?,
    );
    let mut buf = vec![0u8; 1 << 20];
    let mut done: u64 = 0;
    let mut last = std::time::Instant::now();
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if last.elapsed().as_secs() >= 1 {
            last = std::time::Instant::now();
            print!(
                "\r  {:.1} / {:.1} GB",
                done as f64 / 1e9,
                total as f64 / 1e9
            );
            std::io::stdout().flush().ok();
        }
    }
    out.flush().ok();
    println!();
    Ok(())
}

/// Extract a .tar.gz, keeping relative paths.
pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut ar = flate2::read::GzDecoder::new(std::io::BufReader::new(f));
    let mut tar = tar::Archive::new(&mut ar);
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?;
        // Guard against ../ escapes in archives.
        let rel = path
            .components()
            .filter(|c| matches!(c, std::path::Component::Normal(_)));
        let out: PathBuf = dest.join(std::path::PathBuf::from_iter(rel));
        if entry.header().entry_type().is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            entry.unpack(&out).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Saved copy of `GET /repos/ggml-org/llama.cpp/releases/tags/b13132` (asset list).
    fn fixture_assets() -> Vec<Asset> {
        let body = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/llamacpp-b13132-assets.json"
        ))
        .expect("fixture missing");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["tag_name"].as_str().unwrap(), RELEASE_TAG);
        v["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| Asset {
                name: a["name"].as_str().unwrap().to_string(),
                size: a["size"].as_u64().unwrap(),
            })
            .collect()
    }

    #[test]
    fn pinned_build_assets_parse() {
        let assets = fixture_assets();
        assert!(assets.len() >= 30, "expected the full asset list");
        assert!(
            assets
                .iter()
                .any(|a| a.name == "llama-b13132-bin-ubuntu-x64.tar.gz")
        );
    }

    #[test]
    fn picks_cpu_build_on_unknown_hardware() {
        let assets = fixture_assets();
        let a = pick_asset(&assets, Hw::Cpu, "linux", "x86_64").unwrap();
        assert_eq!(a.name, "llama-b13132-bin-ubuntu-x64.tar.gz");
    }

    #[test]
    fn picks_vulkan_for_unknown_gpu() {
        let assets = fixture_assets();
        let a = pick_asset(&assets, Hw::Vulkan, "linux", "x86_64").unwrap();
        assert_eq!(a.name, "llama-b13132-bin-ubuntu-vulkan-x64.tar.gz");
    }

    #[test]
    fn picks_highest_cuda() {
        let assets = fixture_assets();
        let a = pick_asset(&assets, Hw::Cuda, "linux", "x86_64").unwrap();
        assert_eq!(a.name, "llama-b13132-bin-ubuntu-cuda-13.5-x64.tar.gz");
    }

    #[test]
    fn picks_rocm_for_amd() {
        let assets = fixture_assets();
        let a = pick_asset(&assets, Hw::Rocm, "linux", "x86_64").unwrap();
        assert_eq!(a.name, "llama-b13132-bin-ubuntu-rocm-10.0-x64.tar.gz");
    }

    #[test]
    fn unsupported_arch_falls_through_to_none() {
        let assets = fixture_assets();
        assert!(pick_asset(&assets, Hw::Vulkan, "linux", "riscv64").is_none());
        assert!(pick_asset(&[], Hw::Cpu, "linux", "x86_64").is_none());
    }

    #[test]
    fn install_dir_is_under_data_dir() {
        let d = install_dir("b13132");
        assert!(d.ends_with("zorvik/llama.cpp/b13132"), "{d:?}");
    }

    #[test]
    fn picks_other_platforms() {
        let assets = fixture_assets();
        let p = |hw, os, arch| pick_asset(&assets, hw, os, arch).map(|a| a.name);
        assert_eq!(
            p(Hw::Metal, "macos", "aarch64").as_deref(),
            Some("llama-b13132-bin-macos-arm64.tar.gz")
        );
        assert_eq!(
            p(Hw::Cpu, "macos", "x86_64").as_deref(),
            Some("llama-b13132-bin-macos-x64.tar.gz")
        );
        assert_eq!(
            p(Hw::Cpu, "linux", "aarch64").as_deref(),
            Some("llama-b13132-bin-ubuntu-arm64.tar.gz")
        );
        assert_eq!(
            p(Hw::Vulkan, "linux", "aarch64").as_deref(),
            Some("llama-b13132-bin-ubuntu-vulkan-arm64.tar.gz")
        );
        assert_eq!(
            p(Hw::Cuda, "linux", "aarch64").as_deref(),
            Some("llama-b13132-bin-ubuntu-cuda-13.5-arm64.tar.gz")
        );
        assert_eq!(
            p(Hw::Rocm, "linux", "aarch64").as_deref(),
            Some("llama-b13132-bin-ubuntu-vulkan-arm64.tar.gz")
        );
        assert_eq!(p(Hw::Cpu, "windows", "x86_64"), None);
    }
}
