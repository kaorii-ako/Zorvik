# Polish log

## 2026-12-08 (baseline / in-progress session)
- Baseline observed (this workspace): `cargo test` passes (14 lib + 4 TUI tests after snapshot update); `cargo clippy --all-targets -- -D warnings` passes; release binary/build not re-measured in this pass. Prior measured baseline from HANDOFF: cold start ~3.7 ms median, release binary ~17.3 MB (musl/ring), harness median 56 us.
- Fixed build break introduced during inspection: removed stray heredoc marker appended to `src/ui/theme.rs`.
- Reconciled in-progress TUI/theme changes (already in working tree) so they compile: added `short_model`/`backend_label`/`example_prompts`/`is_git_repo` helpers in `src/tui.rs`; updated stale TUI snapshot tests to current render; added `render_no_panic_various_sizes` test.
- Added `/status`, `/model`, `/theme` commands and help entries (`src/main.rs`); status bar de-noised (idle zeros hidden, state chip, ctx used/total% with warn colors) and empty-state screen (header, 3 prompts, tips, git-repo note) in `src/tui.rs`; theme config key + palette module (`src/config.rs`, `src/ui/theme.rs`).
- Robustness: panic hook restores terminal and writes `~/.cache/zorvik/crash-<ts>.log` (`src/main.rs`); bash tool runs with stdin null (already) and kills process group on timeout on unix (`src/tools.rs`).
- Verification: `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test` all pass.
- Not done in this pass (plan remains): Phase 0 audit/firstrun mock script, installer/platform matrix, onboarding TUI rebuild/download manager, doctor/update/clean commands, session resume, full docs/CI/security/trust prompt, and many Phase 1/4/5 items. Blocked by scope/time: full plan is multi-phase; needs staged branches/commits and some platform/manual/GPU validation.

## Phase 0 baseline (2026-12-08)
- `cargo build --release`: success, 28.06 s.
- Release binary size: 16 MB (`target/release/zorvik`).
- Cold start median (20 runs, `--version`): 0.53 ms (min 0.45, max 0.96). Within <200 ms and <50 ms budget.
- `cargo test`: 14 lib + 4 TUI tests pass; clippy -D warnings clean.
- Clean-env smoke (empty HOME, no TTY): prints "no config yet..." help, then proceeds to connect to any llama-server already on :8080 (observed on this dev machine) and drops into REPL instead of exiting. Confusing for first-time users with a stray server; consider refusing to run without config in non-interactive mode.
