use std::path::{Path, PathBuf};
use std::process::Command;

/// (total, used) bytes of the GPU with the most VRAM, from amdgpu sysfs.
/// shortcut: amdgpu only; NVIDIA/Intel need nvidia-smi / other sysfs, add when someone runs one.
pub fn vram() -> Option<(u64, u64)> {
    let read = |p: PathBuf| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter_map(|e| {
            let d = e.path().join("device");
            Some((read(d.join("mem_info_vram_total"))?, read(d.join("mem_info_vram_used"))?))
        })
        .max_by_key(|&(t, _)| t)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Accel {
    Rocm,
    Vulkan,
    Cpu,
}

/// Ask a llama-server binary which GPU backend it was built with.
pub fn probe(bin: &Path) -> Option<Accel> {
    let out = Command::new(bin).arg("--list-devices").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    Some(if s.contains("ROCm") || s.contains("HIP") {
        Accel::Rocm
    } else if s.contains("Vulkan") {
        Accel::Vulkan
    } else {
        Accel::Cpu
    })
}

/// Candidate llama-server binaries: config list first, then PATH. Best backend wins (ROCm > Vulkan > CPU).
pub fn find_llama_server(extra: &[String]) -> Option<(PathBuf, Accel)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cands = extra.iter().map(PathBuf::from).chain(std::env::split_paths(&path).map(|d| d.join("llama-server")));
    let mut best: Option<(PathBuf, Accel)> = None;
    for b in cands.filter(|b| b.is_file()) {
        let Some(a) = probe(&b) else { continue };
        let rank = |a: Accel| match a {
            Accel::Rocm => 2,
            Accel::Vulkan => 1,
            Accel::Cpu => 0,
        };
        if best.as_ref().is_none_or(|(_, x)| rank(a) > rank(*x)) {
            best = Some((b, a));
        }
        if a == Accel::Rocm {
            break;
        }
    }
    best
}
