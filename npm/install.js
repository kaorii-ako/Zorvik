"use strict";
const https = require("https");
const http = require("http");
const fs = require("fs");
const path = require("path");
const crypto = require("crypto");
const { execFileSync } = require("child_process");

const pkg = require("./package.json");
const arch = { x64: "x86_64", arm64: "aarch64" }[process.arch];
const base =
  process.env.ZORVIK_DOWNLOAD_BASE ||
  `https://github.com/kaorii-ako/Zorvik/releases/download/v${pkg.version}`;

function fail(what, why, fix) {
  console.error(`✗ ${what}\n  ${why}\n  → ${fix}`);
  process.exit(1);
}

function get(url, hops = 5) {
  return new Promise((resolve, reject) => {
    (url.startsWith("https:") ? https : http)
      .get(url, { headers: { "User-Agent": "zorvik-npm" } }, (res) => {
        if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location && hops > 0) {
          res.resume();
          return resolve(get(new URL(res.headers.location, url).toString(), hops - 1));
        }
        if (res.statusCode !== 200) {
          res.resume();
          return reject(new Error(`HTTP ${res.statusCode} for ${url}`));
        }
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("end", () => resolve(Buffer.concat(chunks)));
        res.on("error", reject);
      })
      .on("error", reject);
  });
}

async function main() {
  const os = { linux: "linux", darwin: "macos" }[process.platform];
  if (!os || !arch || (os === "macos" && arch !== "aarch64")) {
    fail(
      `no prebuilt zorvik for ${process.platform}-${process.arch}`,
      "prebuilt: Linux x86_64/aarch64, macOS Apple Silicon. Windows: use WSL.",
      "cargo install zorvik"
    );
  }
  const asset = `zorvik-${arch}-${os}.tar.gz`;
  let tar, sums;
  try {
    [tar, sums] = await Promise.all([get(`${base}/${asset}`), get(`${base}/SHA256SUMS`)]);
  } catch (e) {
    fail("download failed", e.message, "check your network, then: npm rebuild -g zorvik-cli");
  }
  const line = sums.toString().split("\n").find((l) => l.trim().endsWith(asset));
  const want = line && line.trim().split(/\s+/)[0];
  const got = crypto.createHash("sha256").update(tar).digest("hex");
  if (!want) fail("checksum missing", `SHA256SUMS has no entry for ${asset}.`, "report this at https://github.com/kaorii-ako/Zorvik/issues");
  if (want !== got) fail("checksum mismatch", `expected ${want}, got ${got}. Nothing was installed.`, "npm rebuild -g zorvik-cli");
  const dir = path.join(__dirname, "vendor");
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const tmp = path.join(dir, asset);
  fs.writeFileSync(tmp, tar);
  execFileSync("tar", ["xzf", tmp, "-C", dir]);
  fs.rmSync(tmp);
  fs.chmodSync(path.join(dir, "zorvik"), 0o755);
  console.log(`✓ zorvik ${pkg.version} (${arch}) installed, sha256 verified`);
}

main();
