//! `zorvik update`: fetch the newest GitHub release, verify its sha256,
//! and swap the running binary. Never touches config, models, or checkpoints.

use sha2::{Digest, Sha256};
use std::io::Read;

const REPO: &str = "kaorii-ako/zorvik";

/// Returns Ok(true) when a new version was installed, Ok(false) when already current.
pub fn run() -> Result<bool, String> {
    let current = env!("CARGO_PKG_VERSION");
    println!("{}", zorvik::style::heading(&format!("zorvik {current}")));

    let tag = latest_tag()?;
    let tag_ver = tag.trim_start_matches('v');
    if tag_ver == current {
        println!(
            "{}",
            zorvik::style::ok(&format!("already up to date ({current})"))
        );
        return Ok(false);
    }
    println!("▸ updating {current} → {tag_ver}");

    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => {
            return Err(zorvik::style::error(
                "unsupported architecture",
                &format!(
                    "zorvik ships prebuilt binaries for x86_64 and aarch64; you are on {other}."
                ),
                &[&format!(
                    "build from source: cargo install --git https://github.com/{REPO}"
                )],
            ));
        }
    };
    let asset = format!("zorvik-{arch}-{}.tar.gz", std::env::consts::OS);
    let base = format!("https://github.com/{REPO}/releases/download/{tag}");

    let tmp = std::env::temp_dir().join(format!("zorvik-update-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;

    println!("▸ downloading {asset}");
    let tarball = download(&format!("{base}/{asset}"), &tmp.join(&asset))?;
    let sha = download(&format!("{base}/{asset}.sha256"), &tmp.join("sha256"))?;

    println!("▸ verifying checksum");
    let expected = std::fs::read_to_string(&sha)
        .map_err(|e| format!("cannot read checksum file: {e}"))?
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    let actual = sha256_file(&tarball)?;
    if expected.is_empty() || expected != actual {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(zorvik::style::error(
            "checksum mismatch — not updating",
            &format!(
                "expected {expected}, got {actual}. The download is corrupt or tampered with."
            ),
            &[
                "retry: zorvik update",
                &format!("or report it: https://github.com/{REPO}/issues"),
            ],
        ));
    }
    println!("{}", zorvik::style::ok("checksum OK"));

    println!("▸ installing");
    let f = std::fs::File::open(&tarball).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let mut binary: Option<Vec<u8>> = None;
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map(|p| p.into_owned()).unwrap_or_default();
        if path.file_name().map(|f| f == "zorvik").unwrap_or(false) {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            binary = Some(buf);
            break;
        }
    }
    let binary = binary.ok_or("archive does not contain a `zorvik` binary")?;
    let _ = std::fs::remove_dir_all(&tmp);

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Write next to the running binary and rename over it: atomic on the same
    // filesystem, and Linux lets you replace a running executable this way.
    let staged = exe.with_extension("new");
    std::fs::write(&staged, &binary).map_err(|e| {
        format!(
            "cannot write {}: {e}. Fix permissions or reinstall with install.sh.",
            staged.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staged, &exe).map_err(|e| format!("cannot replace {}: {e}", exe.display()))?;

    println!(
        "{}",
        zorvik::style::ok(&format!(
            "updated to {tag_ver} — run `zorvik --version` to confirm"
        ))
    );
    Ok(true)
}

fn latest_tag() -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut resp = ureq::get(&url)
        .header("User-Agent", "zorvik")
        .call()
        .map_err(|e| {
            zorvik::style::error(
                "cannot reach github.com",
                &format!("{e}"),
                &[
                    "check your network and retry: zorvik update",
                    "or install manually with install.sh",
                ],
            )
        })?;
    let v: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    v.get("tag_name")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .ok_or_else(|| "github returned no tag_name (rate limited?)".to_string())
}

fn download(url: &str, dest: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mut resp = ureq::get(url)
        .header("User-Agent", "zorvik")
        .call()
        .map_err(|e| format!("download failed for {url}: {e}"))?;
    let mut buf = Vec::new();
    resp.body_mut()
        .as_reader()
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    std::fs::write(dest, &buf).map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    Ok(dest.to_path_buf())
}

fn sha256_file(path: &std::path::Path) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut f = std::io::BufReader::new(f);
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_encodes() {
        assert_eq!(hex(&[0x00, 0x0f, 0xff]), "000fff");
    }

    #[test]
    fn sha_of_known_bytes() {
        // sha256 of the empty string
        let f = std::env::temp_dir().join("zorvik-test-empty");
        std::fs::write(&f, "").unwrap();
        assert_eq!(
            sha256_file(&f).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        std::fs::remove_file(&f).ok();
    }
}
