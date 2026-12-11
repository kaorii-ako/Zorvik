use std::path::{Path, PathBuf};
use std::process::Command;

/// (total, used) bytes of the GPU with the most VRAM: amdgpu sysfs + nvidia-smi.
/// shortcut: Intel dGPUs not read, add when someone runs one.
pub fn vram() -> Option<(u64, u64)> {
    if cfg!(target_os = "macos") {
        let out = Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        return unified(&String::from_utf8_lossy(&out.stdout));
    }
    let read = |p: PathBuf| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    let amd = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let d = e.path().join("device");
            Some((
                read(d.join("mem_info_vram_total"))?,
                read(d.join("mem_info_vram_used"))?,
            ))
        });
    let nv = Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.total,memory.used",
            "--format=csv,noheader,nounits",
        ])
        .output();
    let nv = nv
        .map(|o| nvidia(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    amd.chain(nv).max_by_key(|&(t, _)| t)
}

/// Apple Silicon shares RAM with the GPU; plan on 65% of `hw.memsize` as usable, none used.
fn unified(memsize: &str) -> Option<(u64, u64)> {
    memsize
        .trim()
        .parse::<u64>()
        .ok()
        .map(|b| (b / 100 * 65, 0))
}

#[test]
fn unified_memory_is_65_percent() {
    assert_eq!(unified("17179869184\n"), Some((11166914915, 0)));
    assert_eq!(unified(""), None);
}

/// nvidia-smi CSV lines "total, used" in MiB -> bytes.
fn nvidia(csv: &str) -> Vec<(u64, u64)> {
    let mib = |s: &str| s.trim().parse::<u64>().ok().map(|v| v << 20);
    csv.lines()
        .filter_map(|l| l.split_once(','))
        .filter_map(|(t, u)| Some((mib(t)?, mib(u)?)))
        .collect()
}

#[test]
fn parses_nvidia_smi() {
    assert_eq!(nvidia("8151, 6520\n"), vec![(8151 << 20, 6520 << 20)]);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Accel {
    Rocm,
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

/// Command for a llama-server binary with its own dir and sibling dirs holding libcudart (release zips ship
/// cudart-* next to llama-*) on LD_LIBRARY_PATH. Without them a CUDA build loads no GPU backend and runs on CPU.
pub fn llama_cmd(bin: &Path) -> Command {
    let dir = bin.parent().unwrap_or(Path::new("."));
    let has_cudart = |d: &Path| {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("libcudart"))
    };
    let sibs = dir
        .parent()
        .and_then(|p| std::fs::read_dir(p).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path());
    let mut paths: Vec<PathBuf> = std::iter::once(dir.to_path_buf())
        .chain(sibs.filter(|d| d != dir && has_cudart(d)))
        .collect();
    paths.extend(std::env::split_paths(
        &std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
    ));
    let mut c = Command::new(bin);
    c.env(
        "LD_LIBRARY_PATH",
        std::env::join_paths(paths).unwrap_or_default(),
    );
    c
}

/// Ask a llama-server binary which GPU backend it was built with.
pub fn probe(bin: &Path) -> Option<Accel> {
    let out = llama_cmd(bin).arg("--list-devices").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    Some(if s.contains("ROCm") || s.contains("HIP") {
        Accel::Rocm
    } else if s.contains("CUDA") {
        Accel::Cuda
    } else if s.contains("Metal") || s.contains("MTL") {
        Accel::Metal
    } else if s.contains("Vulkan") {
        Accel::Vulkan
    } else {
        Accel::Cpu
    })
}

/// Candidate llama-server binaries: config list, then zorvik's install dir, then PATH.
/// Best backend wins (ROCm/CUDA > Vulkan > CPU).
pub fn find_llama_server(extra: &[String]) -> Option<(PathBuf, Accel)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let installed_dirs = crate::config::llama_install_dirs();
    let installed = installed_dirs.iter().map(|d| d.join("llama-server"));
    let cands = extra
        .iter()
        .map(PathBuf::from)
        .chain(installed)
        .chain(std::env::split_paths(&path).map(|d| d.join("llama-server")));
    let mut best: Option<(PathBuf, Accel)> = None;
    for b in cands.filter(|b| b.is_file()) {
        let Some(a) = probe(&b) else { continue };
        let rank = |a: Accel| match a {
            Accel::Rocm | Accel::Cuda | Accel::Metal => 2,
            Accel::Vulkan => 1,
            Accel::Cpu => 0,
        };
        if best.as_ref().is_none_or(|(_, x)| rank(a) > rank(*x)) {
            best = Some((b, a));
        }
        if rank(a) == 2 {
            break;
        }
    }
    best
}
