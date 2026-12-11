# Ship status & next-agent plan

Written 2026-12-10 after the P5 commit + start of P6. Companion to `SHIP_PLAN.md`
(the phase list) and `HANDOFF.md` (feature history). Read this first, then
`SHIP_PLAN.md` for the full spec of each phase.

**Working rules (from SHIP_PLAN/TUI_PLAN §0):** one phase at a time; build +
test + clippy + commit + report per phase; do not change agent behavior
except where the phase says so. `TUI_PLAN.md` is now in the repo.

## Where we are

| Phase | State | Notes |
|---|---|---|
| P0 CLI hygiene | **done** (`2011747`) | `--help`, exit-2 unknown flags w/ did-you-mean, subcommands, `src/style.rs`, `__pycache__` untracked |
| P1 installer | **done** (`ca40c24`) | POSIX `install.sh`, `zorvik update`, `scripts/uninstall.sh` |
| P2 doctor | **done** (`60ce253`) | `src/doctor.rs`, 10 checks, `--json`, unit-tested with faked env |
| P3 llama.cpp provisioning | **done** (`77412fe`) | `src/llama_install.rs`, pinned prebuilt, `setup --install-llama` |
| P4 model download + startup screen | **done** (`3bd8cf1`) | `src/download.rs` (resume/`.part`), `tui::boot()` startup screen |
| P5 wizard v2 | **done** (`8d827ca`) | `src/wizard.rs`; arrow-key steps, auto-detect, `api_key_env`, hidden key input, atomic 0600 write, `setup --yes` non-interactive path. Verified end-to-end in a pty. |
| P6 in-app experience | **done** | /mode, /doctor, TUI /setup → wizard, 2.6 empty state, auto hint, new-project /plan hint, friendly backend errors; running server: model from /v1/models, ctx = min(cfg, /props), never spawns. /models stays inline text search (no terminal handoff needed) |
| TUI 1 split + demo | **done** | src/tui/{mod,app,view,text,demo}.rs, `--tui-demo` before config load |
| TUI 2 safety + input | **done** | docked permission prompt (titles, danger, scroll, keys always shown), bracketed paste (ignored during prompt), term_on/off restores flags around /setup + panic, scrolling popup |
| TUI 3 theme + text | **done** | `style::Theme` (TRUE/ANSI/NONE, detect), old `ui::theme::Palette` removed, unicode-width word wrap w/ hanging indent, light markdown, ANSI/control strip, tabs→4 |
| TUI 4 turn rail | **done** | Ui::turn_start/turn_end/undone, rail numbers = ckpt.n+1 (local count w/o git), plan steps numbered, tool states Running/Ok/Failed/Denied, right-aligned meta, Kind diff, ctrl+o, failed auto-expands last 6 |
| TUI 5 header/status | **done** (`8d24e42`) | header row, 2.6 empty state, plan panel ≥100 / line <100, narrow <60, priority status segments, ctx colors + /compact, hints; snapshots 120x30/80x24/40x15, 10x5 no panic |
| TUI 6 editor + motion | **done** (`b99de13`) | caret editing, Up/Down lines then history, soft-wrap ≤6 rows, reasoning `▸ thought for Ns` (ctrl+t/click), elapsed spinner, scroll hold + `↓ new output` |
| TUI 7 finish | **done** | per-item wrap cache, README keys table, HANDOFF entry, blank row under header, narrow `a always`; tmux checks 120x30/80x24/40x15/NO_COLOR via --tui-demo. Fixed boot-screen hang when server already running (sender never dropped). Live run: see Ship checklist results |
| P7 docs | **done** (`f8f7a27`) | README (pitch→GIF→install→first run→features→privacy), docs/{backends,config,safety,troubleshooting}.md (+ test that every doctor check has a section), CHANGELOG, SECURITY, CONTRIBUTING, issue templates (ask doctor output), docs/demo.tape. Privacy claim checked by grep: network = backend, huggingface, github (llama/update), user MCP. `<cmd> --help` now works. **UNVERIFIED:** docs/demo.gif not recorded (no vhs) |
| P8 release engineering | **done** (`f92180e`) | npm bin was a hand-copied binary (gitignored `bin/zorvik`) → now node shim + `install.js` postinstall (downloads tarball + SHA256SUMS, verifies, tested against local fake release incl. mismatch). ci.yml: fmt, clippy -D, test, shellcheck, version check, node --check. release.yml: tag/Cargo/npm/CHANGELOG version check, x86_64 + aarch64 musl (native arm runner), SHA256SUMS + per-asset .sha256, attest-build-provenance, notes from CHANGELOG, crates + npm (--provenance) publish when tokens set. Fixed `zorvik update` arch bug (`x86` → `x86_64`). shellcheck 0.12 clean (podman). **UNVERIFIED:** workflows not run on GitHub; aarch64 build; npm/crates publish |
| P9 more platforms | **done (code), UNVERIFIED (hardware)** (`5a915d4`) | `pick_asset(assets, hw, os, arch)`: Linux arm64 (cpu/vulkan/cuda), macOS arm64/x64 Metal, names from saved b13132 fixture; `Hw::Metal`, `Accel::Metal`; macOS VRAM = 65% of `sysctl hw.memsize`; installer: macOS Apple Silicon asset, Intel Mac + MINGW/MSYS → WSL message; `zorvik update` + npm pick `zorvik-<arch>-<os>.tar.gz`; release adds aarch64-apple-darwin; ci.yml platforms job (ubuntu-24.04-arm, macos-14); docs/platforms.md (WSL supported route). README still advertises Linux x86_64 + WSL only. **UNVERIFIED:** macOS compile (ring can't cross-build here), aarch64 run, Metal probe string, WSL GPU |
| TOKEN | **done** | `explore` tool → `swarm::explore` (read-only Agent, own context, ≤300 words, no nesting); tool output head+tail, `tool_max_lines`=80 / `tool_max_bytes`=6000 configurable; identical repeated read/glob/grep/git results stubbed; auto-compact at `compact_at`=0.75: old tool results dropped first, summary only if still >60%, earlier user messages kept verbatim in the ledger; prefix byte-stable (test: each request's messages are a prefix of the next, tools identical); repo map only when `repomap::signature` changes, capped at ctx/16; status bar `turn N tok` + per-turn cache %, `/cost` shows last turn. SYSTEM text unchanged |

## P7 — docs (next after P6)

- README: one-line pitch → 20-second demo GIF → install (one command) → first
  run → what it can do → details. Currently install options come before the pitch.
- `docs/demo.tape` for [VHS](https://github.com/charmbracelet/vhs). Requires a
  `zorvik --tui-demo` flag that doesn't exist yet — add it (deterministic fake
  stream, no model) or record with a mock server (`tests/mock_server.py` exists).
- `docs/backends.md`, `docs/config.md` (every key from `src/config.rs`),
  `docs/safety.md` (modes + dangerous list from `src/tools.rs::danger`),
  `docs/troubleshooting.md` (generated from doctor failure strings).
- Privacy claim check: `grep -rn "ureq\|reqwest\|HttpStream" src/` and confirm
  only backend URL, huggingface.co, api.github.com are contacted before writing
  "no telemetry" in README.
- `CHANGELOG.md` (Keep a Changelog), `SECURITY.md`, `CONTRIBUTING.md`,
  `.github/ISSUE_TEMPLATE/bug.yml` asking for `zorvik doctor` output.

## P8 — release engineering

- New `.github/workflows/ci.yml`: `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`,
  `shellcheck install.sh`. Existing `release.yml` only runs `cargo test`.
- Release workflow: add `aarch64-unknown-linux-musl`, single `SHA256SUMS`,
  `actions/attest-build-provenance`.
- npm: check how `npm/bin/zorvik` gets populated (package.json + workflow
  suggest by hand). Prefer postinstall shim downloading the verified release
  asset. Add a version-agreement check: `Cargo.toml` == `npm/package.json` ==
  git tag; fail release otherwise. Fix the README npm name (`zorvik-cli`, not
  `zorvik`) — check if P0 already fixed it in npm/README.md.
- Release notes from `CHANGELOG.md`.

## P9 — platforms (last; can't be fully verified on this machine)

- macOS Apple Silicon: memory = `sysctl -n hw.memsize`, treat ~65% as usable in
  `src/gpu.rs` model picking; Metal prebuilt choice in `src/llama_install.rs`.
- Linux aarch64: installer branch + CI build.
- Windows: document WSL as the supported route; no native work.
- **SHIP_PLAN rule: do not advertise a platform until its clean-machine test
  passes.** This dev box is Linux x86_64 only — mark anything P9 as untested in
  the commit message and README until someone tests it.

## Environment notes for the next agent

- Repo: `~/projects/Zorvik`, branch `master`, remote `origin`. Rust, tests take
  ~1s. `zorvik doctor` works on this box.
- Do NOT run the interactive wizard against the real
  `~/.config/zorvik/config.toml` without checking for a `.toml.bak` — the
  wizard backs up and overwrites. Tests should use temp dirs (they do).
- pty-testing trick used for P5: python `pty.fork()` + send `\x1b[B\r`, read
  output; good for verifying TUI/wizard changes without a human.
- `tests/firstrun.sh`, `tests/install.sh`, `tests/bench.sh`,
  `tests/mock_server.py` exist for container/CI-style verification.
- Known gap from HANDOFF: TUI has never had a live model run. Ship checklist
  requires one recorded end-to-end session before tagging 1.0.
## TOKEN measurements (2026-12-11)

Scripted mock server (glob → read all → grep → read all again → bash with 400 log lines → done), every
fixture in `tests/fixtures/`, tokens estimated as request bytes / 4. Real model too slow (~5 tok/s) for a full run.

| scenario | total before | total after | change | last request before | after | change | prefix stable |
|---|---|---|---|---|---|---|---|
| 1 turn (`-p`), 10 fixtures | 91 617 | 93 099 | +1.6% | 23 166 | 22 039 | −4.9% | yes / yes |
| 3 turns (`--plain`), 10 fixtures | 140 559 | 139 016 | −1.1% | 24 905 | 23 075 | −7.3% | yes / yes |

Honest read: the fixtures are tiny (2 files, <300 bytes each), so the new `explore` schema (~50 tokens per request)
nearly cancels the savings. Gains grow with file size, session length and context pressure (compaction,
repo map skip, read stubs); those paths are covered by `agent::token_tests` but not benchmarked on a real model.
**UNVERIFIED:** explore quality and cache hit % on a live model.

## Ship checklist results (2026-12-11, SHIP_PLAN §5)

Audited on this box (Fedora, SELinux Enforcing). Nothing marked PASS without a
run check; hardware / live-model / GitHub-hosted items are UNVERIFIED by rule.

- [x] **Clean-container install test — PASS.** `ZORVIK_TEST_IMAGE=<img> sh tests/install.sh`
  for debian:stable-slim, ubuntu:22.04, fedora:latest, archlinux:latest — each
  printed "3 checks run", zero failures, no skipped checks. `podman -v` mounts
  carry `:Z` (/src) / `:z` (/work); unreadable mount exits 99 → FAIL.
- [ ] **Fresh-machine first answer, Enter/Y only — UNVERIFIED.** Mock-backend
  smoke passed (`sh tests/firstrun.sh`); full unattended run needs a real
  llama.cpp + model download (multi-GB) and a live session — not run here.
- [x] **Network drop mid-download resumes — PASS.** `cargo test --test
  download_resume` → 1 passed (fake HF API, kill mid-file, `.part` kept,
  `Range` resume continues).
- [x] **Ctrl-C leaves terminal restored, nothing half-written — PASS.** pty
  test: wizard Esc → exit 0, no config written ("cancelled; nothing was
  written"); download cancel keeps `.part` (download_resume test); TUI
  ctrl+c = press-twice quit, panic hook calls `term_off` + `ratatui::restore`
  (src/main.rs, src/tui/app.rs, src/tui/demo.rs).
- [x] **NO_COLOR / TERM=dumb / piped / 40-col — PASS.** tmux 40x15 TERM=dumb
  NO_COLOR `--tui-demo` renders cleanly; NO_COLOR output contains 0 ANSI
  escapes; piped `-p` works (firstrun.sh); piped `--tui-demo` now exits 1 with
  a clear message instead of panicking (fixed in src/tui/demo.rs).
- [x] **Every error path has a `→` action — PASS (sampled + guaranteed
  fallback).** Unknown flag (exit 2, did-you-mean + →), doctor failures (→
  fix), `update` errors (style::error), backend errors (`friendly_error`);
  top-level handler now appends `→ zorvik doctor` / `→ zorvik --help` when an
  error carries no action (src/main.rs).
- [x] **Config 0600; no API key in doctor --json / logs — PASS.** Wizard test
  `write_is_atomic_and_0600`; manual temp-HOME run: config `-rw-------`,
  `doctor --json` with `api_key = "SEKRET123"` → key absent from output.
  Fixed: `doctor --json` exited 0 despite a failed check; now exits 1
  (src/main.rs).
- [x] **`--help`, `doctor`, `update`, unknown flags — PASS.** `--help` exit 0;
  `--hepl` exit 2 + did-you-mean; `doctor` exit 0 clean / 1 on failure;
  `update` → "already up to date (0.1.2)".
- [x] **README matches reality — PASS.** npm name `zorvik-cli` everywhere;
  platforms line matches P9 status (Linux x86_64 + WSL advertised only);
  documented commands exist as subcommands.
- [ ] **CI green; release checksums + provenance; versions equal — UNVERIFIED.**
  Version agreement checked locally: Cargo.toml 0.1.2 = npm/package.json
  0.1.2, CHANGELOG has [0.1.2]. GitHub Actions runs and release publish not
  executed from here (rule: CI runs = UNVERIFIED).
- [ ] **Real model session recorded once — UNVERIFIED.** No live model
  session run (rule).

Counts: **8 PASS · 0 FAIL · 3 UNVERIFIED** (fresh-machine full run, CI/release
runs, live model session — all require hardware, network-heavy provisioning or
a live model, per the audit rules).

### Coordinator notes (2026-12-11)

- Working tree was found dirty from a previous run: README.md was corrupted
  (131 NUL bytes, broken "More" section) → restored from HEAD; out-of-scope
  uncommitted edits in src/main.rs + src/tui/mod.rs reverted. The error-path
  formatting in src/main.rs was re-added as the §5 item-6 fix.
- Audit code fixes (uncommitted before this pass): `doctor --json` exit code,
  piped `--tui-demo` friendly error, top-level `→` fallback. Committed
  separately from the two planned commits to keep messages honest.
- `.opencode/` (agent definitions) and `.tmpdir/` (scratch) added to
  .gitignore so the tree stays clean.
