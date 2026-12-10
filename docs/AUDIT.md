# Zorvik first-run audit (Phase 0.1)

Concrete friction points for a first-time user. Format: `file:line` — what happens — what should happen.

## Install
- `install.sh:1-44` — hardcodes `zorvik-x86_64-linux.tar.gz`; only Linux x86_64; no OS/arch detection, no macOS/Windows, no `--version`/`--prefix`/`--uninstall`, no wget fallback, no PATH edit (only warns). — Should detect platform, verify sha256, install per OS, modify PATH idempotently.
- `.github/workflows/release.yml:1-40` — only `x86_64-unknown-linux-musl` built; no matrix, no attestation, no npm/crates publish. — Build all targets with checksums + attestations.
- `npm/package.json` (not shown fully) — npm package Linux x86_64 only per HANDOFF.

## First run / onboarding
- `src/main.rs:58-75` — if no config and no TTY, prints help and exits; OK. If TTY, runs `onboard::run` (stdin wizard), not a TUI. `/setup` in TUI suspends to run the stdin wizard externally. — Wizard should be a real TUI flow runnable inside the app.
- `src/onboard.rs:1-100+` — stdin prompts; no resume on killed download; model download delegated to `server::start` via llama-server `-hf` (no progress control, observed 0.4 MiB/s). — Own downloader with resume/progress/cancel.
- `src/pick.rs:12-40` — `CATALOG` has only 4 entries; no 6/8/12/16/24 GB VRAM tier picks besides Qwen3-4B; no Apple unified memory tiers. — Add entries per VRAM tier + move to embedded data file.
- `src/gpu.rs:8-20` — VRAM detection only amdgpu sysfs + nvidia-smi; no Apple/Intel/Vulkan fallback; returns None on failure but callers may print confusing errors. — Platform-correct detection, never crash.
- `src/server.rs:95-140` — on spawn failure the error points at log file but no OOM/ctx retry messaging beyond slot retry; slow first download (up to 30 min) with no progress to user. — Surface elapsed/VRAM fill and retry cause.

## TUI first impression
- `src/tui.rs` (lines() ~230-260) — hardcoded `Color::Cyan/Green/Red/Yellow` instead of `self.palette`; violates theme centralization. — Route through palette.
- `src/tui.rs:wrap` — counts chars, not display width (CJK/emoji overflow) (comment acknowledges). — Use `unicode-width`.
- `src/tui.rs` — default borders are `Block::bordered()` (Plain); plan wants Rounded with ASCII fallback. — Add border-type selection by UTF-8/`ZORVIK_ASCII`.
- `src/tui.rs` input cursor — only placed at end of input (Backspace pops; no mid-text cursor). — Add cursor movement/editing.
- `src/tui.rs` empty-state `example_prompts()` — returns identical prompts regardless of project type (detection removed). — Detect Cargo.toml/package.json/pyproject.toml and tailor.
- `src/tui.rs` status bar — model name not middle-truncated; tok/s only while busy (OK); ctx colored whole bar not per-segment (minor).
- `src/main.rs:server::start` runs before TUI, blocking startup on model download/health (up to minutes). — Health/MCP in background with loading chip; input usable while loading.
- `src/tui.rs` no `/theme`, `/model`, `/status` initially (now added in this pass).

## Runtime robustness
- `src/tools.rs:cmd` — on timeout kills only the direct child; backgrounded grandchildren can survive; no process-group kill originally (now added). Bash tool output limit OK.
- `src/server.rs:Drop` — kills child but not process group; no orphan detection on next start. — Add pid file + orphan cleanup.
- `src/main.rs` — no panic hook originally (now added) to restore terminal; no crash report (now added).
- `src/errors.rs` — does not exist; errors are raw `e.to_string()` / serde messages without hints. — Add helper type carrying `hint`.
- `src/tui.rs` — no reduced-motion (`ZORVIK_NO_ANIM`) handling for spinners.

## Trust / security
- `src/tools.rs` danger check uses lexical path check; symlink escape known gap (HANDOFF).
- `src/main.rs`/config hooks — project-level `.zorvik/config.toml` hooks/MCP run without a trust prompt (HANDOFF).
- `src/mcp.rs` imports Claude configs without trust confirmation.

## Docs / repo
- `HANDOFF.md`, `SPEC.md` in repo root instead of `docs/internal/`.
- No `docs/AUDIT.md`, `docs/CONFIG.md`, `TROUBLESHOOTING.md`, issue templates, CI matrix beyond release.
- README claims not all backed by measured numbers/docs.

## Performance baseline (from HANDOFF, 2026-12-08)
- Cold start median: ~3.7 ms (target <200 ms, budget check <50 ms).
- Harness per tool call: median 56 us, max 130 us (target <20 ms).
- Release binary: ~17.3 MB (musl/ring).
- Bench: 5/10 pass with 2B model; small models (<7B) unreliable for agentic tasks.
EOF
echo done