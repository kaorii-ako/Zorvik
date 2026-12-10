# Zorvik: path to a shippable product

Companion to `TUI_PLAN.md` (which covers the in-app screen). This file covers everything a user touches **before and around** it: install, first run, model download, setup, errors, updates, docs, releases.

Written against v0.1.2 (`fe04551`). Based on reading the source and user screenshots.

---

## 1. What "A-level" means here (measurable)

| Goal | Target |
|---|---|
| Fresh Linux machine to first answer from a model | **under 5 minutes** of user attention, 3 commands or fewer, no docs needed |
| No dead ends | Every failure says what happened, why, and the exact command that fixes it |
| No silent waits | Anything over 2 seconds shows progress (downloads show size, speed, ETA) |
| Looks the same everywhere | Installer, wizard, doctor and TUI share one palette, glyph set and wording |
| Works with no color, no TTY, narrow terminals | `NO_COLOR`, pipes, 40 columns, tmux, ssh |
| Safe by default | API keys never echoed, config file `0600`, installer verifies checksums |
| Trustworthy releases | Checksums + provenance, changelog, tested on clean machines |

## 2. Problems found (from the code)

**Install**
1. `install.sh` only works on x86_64 Linux. It never checks `uname`, so other machines get a confusing failure.
2. No version pin, no uninstall, no update command.
3. README says `npm install -g zorvik` in the npm package, but the package is `zorvik-cli`. Wrong name in docs.
4. 16 `__pycache__/*.pyc` files are committed under `tests/fixtures/`.

**First run**
5. **Dead end:** if `llama-server` is not installed, zorvik exits with one line. Most new users hit this first. Nothing helps them install it.
6. **Silent wait:** `server::start` can block up to 30 minutes while a multi-GB model downloads. The user sees a blank terminal. This is the worst moment in the whole product.
7. Wizard step counter is `[n/5]` but the Ollama and remote paths never print steps 2–4. Local path prints "5/5 Save" only after everything else.
8. Wizard accepts any text for permission mode and KV type (typo gives a config error later).
9. API key is typed visibly and the config file gets default permissions (usually world-readable `644`).
10. The wizard's summary box has no right border; the banner box widths are hand-counted.
11. Wizard is plain line prompts: no arrow-key selection, no back, no Ctrl-C handling.

**CLI**
12. No `--help`. Unknown flags are ignored, so `zorvik --hepl` starts the agent.
13. No `doctor`, `update`, `config`, `models` commands outside the TUI.

**Platform**
14. VRAM detection reads `/sys/class/drm`, so macOS and Windows can't auto-pick a model.

**In the TUI**
15. Welcome box border is broken by the long model name. Model and mode are repeated again in the status bar.

## 3. One shared design language

Create `src/style.rs` (shared by installer-style output, wizard, doctor and the TUI; **move** `Theme` here and make `tui/theme.rs` re-export it).

Palette, same values as `TUI_PLAN.md` §3:
`accent` periwinkle · `ok` green · `err` red · `warn` amber · `muted` grey.

Glyphs, same everywhere: `✓` done · `✗` failed · `▸` current · `·` pending · `!` warning · `→` suggested fix.

Helpers every printed screen must use (no raw `\x1b[...]` anywhere else):

```rust
style::heading("Backend")        // accent, bold
style::ok("llama-server found")  // ✓ in green
style::fail("no GPU found")      // ✗ in red
style::warn("CPU-only build")    // ! in amber
style::hint("run: zorvik doctor")// → muted
style::kv("model", value)        // aligned "key   value" rows
style::progress(done, total, ..) // bar + speed + eta, one line, \r redraw
```

Rules: honor `NO_COLOR`; detect truecolor vs 16 colors (`COLORTERM`); when stdout is not a TTY print plain lines with no `\r` redraws; wrap at terminal width (default 80); middle-truncate long paths and model ids (`unsloth/Qwen4-…-GGUF:Q4_K_M`).

**Error format** (all user-facing errors go through one function):

```
 ✗ llama-server not found
   zorvik needs llama.cpp to run a local model.

   → zorvik setup --install-llama      download it for your GPU
   → zorvik setup                      use Ollama or a remote API instead
   → https://github.com/kaorii-ako/Zorvik#backends
```

Format: one `✗` headline, one plain sentence of why, then 1–3 `→` actions that are **exact commands**. No stack-style text, no "Error:" prefix.

## 4. Phases

Same working rules as `TUI_PLAN.md` §0: one phase at a time, build + test + clippy, commit, report. Do not change agent behavior.

### P0: hygiene

- `git rm -r --cached tests/fixtures/**/__pycache__`; add `__pycache__/` and `*.pyc` to `.gitignore`.
- Fix the npm README name (`zorvik-cli`) and make README, npm README and crates.io description say the same thing.
- Add `--help` / `-h` and reject unknown flags with exit code 2 and `did you mean`. Subcommands: `setup`, `doctor`, `update`, `models`, `version`. Keep `--setup`, `-p`, `--swarm`, `--plain` working.
- Create `src/style.rs` (§3) and move the wizard's `bold/dim/green…` helpers onto it.

`--help` target:

```
zorvik 0.1.2: terminal coding agent for local and remote models

USAGE
  zorvik [options]              start in this directory
  zorvik -p "<task>"            run one task and print the result
  zorvik <command>

COMMANDS
  setup       choose a backend and model
  doctor      check your install and tell you how to fix problems
  models      search Hugging Face for GGUF models
  update      install the latest release

OPTIONS
  --plain     no TUI, line-by-line output
  --swarm     run planner, coder and reviewer subagents
  -V, --version   -h, --help
```

Done when: `zorvik --hepl` prints an error and the usage hint; `cargo test` passes.

### P1: installer

Rewrite `install.sh` (POSIX sh, shellcheck-clean).

- Detect `uname -s` / `uname -m`. Supported: `Linux x86_64` now. Anything else prints which platforms exist and the `cargo install` fallback, exit 1.
- Options by env var: `ZORVIK_VERSION=v0.1.2`, `ZORVIK_INSTALL_DIR=...`.
- Download, verify sha256 (`sha256sum` or `shasum -a 256`), install, run `zorvik --version` to prove it works.
- If the install dir is not on `PATH`, print the exact line for the user's shell (`bash`, `zsh`, `fish` from `$SHELL`) and offer to append it (default **no**, ask).
- Use `curl` or `wget`, whichever exists. Fail with a clear message if neither.
- Same visual language as §3 (color only when stdout is a TTY, honors `NO_COLOR`).
- End by pointing at the next step.

Also add `zorvik update`: fetch latest release metadata, compare versions, download to a temp file, verify sha256, replace the binary atomically (rename), print old → new version. Add `scripts/uninstall.sh` and a README line for it. Never delete the user's config unless `--purge`.

Done when: the script passes `shellcheck`; tested by hand in clean `debian:stable`, `ubuntu:24.04`, `fedora` and `archlinux` containers (curl present, no Rust, no llama.cpp).

### P2: `zorvik doctor`

The single command users run when anything is wrong, and the first thing to ask for in bug reports.

```
 zorvik doctor

 ✓ zorvik        0.1.2 · x86_64-linux
 ✓ config        ~/.config/zorvik/config.toml
 ✓ config perms  0600
 ✗ llama-server  not found
     → zorvik setup --install-llama
 ✓ gpu           AMD Radeon RX 7800 XT · 11.2 GB free · Vulkan
 ✓ model         unsloth/Qwen4-35B-A3B-GGUF:Q4_K_M · cached (21.4 GB)
 ✓ disk          88 GB free in ~/.cache
 ! network       huggingface.co unreachable (only needed to download models)
 ✓ git           found (needed for /undo and repo map)

 1 problem, 1 warning.  Share this output when you report a bug.
```

Checks (each is a small function returning `Ok | Warn | Fail` plus an optional fix command): binary version, config parse, config permissions, backend reachability for non-local backends, `llama-server` found and which accelerator, VRAM, whether the configured model is already cached, free disk vs model size, HF reachability, `git`, terminal truecolor and size, keyboard enhancement support (so `Shift+Enter` works; if not, say `use Alt+Enter`).
Exit code 0 if no failures, 1 otherwise. `--json` for scripts.
Redact `api_key` anywhere it could appear.

Done when: each failure state has a unit test with a faked environment.

### P3: provision llama.cpp (removes the biggest dead end)

`zorvik setup --install-llama`, also offered automatically when setup or first run finds no `llama-server`. **Ask before downloading** and show size.

- Pick the build by detected hardware: Vulkan (AMD, Intel, NVIDIA fallback), CUDA if a matching prebuilt exists, otherwise CPU.
- Download the official prebuilt release from `github.com/ggml-org/llama.cpp`. **Do not guess asset names.** At implementation time, read the latest release's asset list through the GitHub API, write down the naming pattern, pin one known-good build number in code, and add a test that parses a saved copy of that asset list.
- Install to `~/.local/share/zorvik/llama.cpp/<build>/` and make `find_llama_server` search there after config and `PATH`.
- Verify by running `llama-server --version` and the existing `probe`. If it fails, delete the folder and show a fix.
- Fall back message when no prebuilt matches: link to llama.cpp build docs, and offer Ollama.

Done when: on a clean container (CPU build) the flow installs, `doctor` goes green, `probe` reports CPU. State clearly in the report that GPU paths were not tested if there is no GPU.

### P4: model download and the startup screen (fixes the silent wait)

Today `llama-server -hf` downloads inside the child process and zorvik just waits. Replace with two stages, both visible:

1. **Download (Zorvik does it).** For `org/repo:quant`, ask the HF API for the file list and sizes (the wizard already calls it), download the `.gguf` into the llama.cpp cache location (or `~/.cache/zorvik/models`) with:
   - resume (`Range` header) and a `.part` file,
   - size check against the API, sha256 check when HF gives `lfs.sha256`,
   - `progress` line: bar, `GB done / GB total`, speed, ETA.
   - Multi-part GGUFs (`-00001-of-00003`): download all, pass the first to `-m`.
   - Then start with `-m <path>` instead of `-hf`.
   - If HF is unreachable but the file exists, skip straight to loading.
2. **Load.** Poll `/health` while showing a spinner and the last useful line of `llama-server.log`.

Startup screen (shown before the TUI opens; reuse the TUI frame so there is no flash):

```
 zorvik 0.1.2   ~/code/myapp

 Starting your model

 ✓ llama.cpp      Vulkan · build b6xxx
 ▸ Model          unsloth/Qwen4-35B-A3B-GGUF:Q4_K_M
   ▰▰▰▰▰▰▰▱▱▱▱▱▱▱  9.4 / 21.4 GB   62 MB/s   ~3 min left
 · Load into GPU
 · Ready

 First run only. The model is cached for next time.      ctrl+c cancel
```

Rules: Ctrl-C cancels cleanly and leaves the `.part` file for resume; failures show the §3 error format with the log path; if everything is cached the screen should flash by in under a second or be skipped.
Move `server::start` onto a worker thread that sends `Progress` events; the main thread draws.

Done when: unplugging the network mid-download then re-running resumes; killing at 50% then re-running continues, not restarts.

### P5: setup wizard v2

Keep the current flow's choices, change how it feels. Use a prompt library (`cliclack` or `inquire`; pick one that builds under musl and degrades without a TTY) or hand-roll with `crossterm`.

- Arrow-key lists with a default selected, Enter to confirm, Esc/Ctrl-C to quit without writing anything, `←`/`b` to go back one step.
- Fixed step list: **Backend → Model → Safety → Review**. Number once, consistently, on every path.
- **Auto-detect first.** Before asking, check for a running Ollama on `:11434` and a running llama-server on `:8080`; if found, preselect it: `Found Ollama running. Use it? [Y/n]`.
- **Safety** step explains the three modes in one line each, default `reads`, and `auto` needs a second confirm with the sentence "runs commands without asking, except dangerous ones".
- **API key:** hidden input, or `Use env var instead? ZORVIK_API_KEY`. Support `api_key_env = "NAME"` in config so the key never touches disk. Write the file with mode `0600` (set on creation, not after).
- Validate: URL parses, model non-empty, ctx is a number ≥ 2048, KV type is one of the allowed list (pick a list).
- Write config atomically (temp file then rename) and keep a `config.toml.bak` if overwriting.
- Review screen with right-aligned values, no hand-drawn boxes (compute widths).
- Non-interactive: `zorvik setup --yes --backend ollama --url … --model … --mode reads` writes the config with no prompts. Use this in docs and CI.

Done when: tests for the validators, for the written TOML (round-trips through `config::load`), and for `0600` on Unix.

### P6: in-app experience

Product-specific additions:

- Empty state shows the three most useful next actions, not tips about keys already shown in the footer.
- `/setup` and `/models` hand the terminal to the wizard and come back cleanly (restore keyboard flags, bracketed paste).
- `/doctor` runs the same checks inside the app as a note.
- First message of a brand-new project suggests `/plan`.
- Errors from the backend mid-session (connection refused, 500, context overflow) use the §3 error format with a retry hint, never raw JSON.
- A one-time, dismissible hint when `mode = auto`: "auto runs commands without asking. /mode reads to change."

### P7: docs

- README top section in this order: one-line pitch, **a 20-second demo GIF**, install (one command), first run, what it can do, then details.
- Add: `docs/backends.md`, `docs/config.md`, `docs/safety.md`, `docs/troubleshooting.md` (generated from the `doctor` failure list so they stay in sync).
- Say plainly: no telemetry, files stay local, only talks to your backend, Hugging Face and GitHub releases. Verify with `grep` for network calls before claiming it.
- `CHANGELOG.md` (Keep a Changelog format), `SECURITY.md`, `CONTRIBUTING.md`, issue templates that ask for `zorvik doctor` output.

### P8: release engineering

- **CI on every push and PR** (separate `ci.yml`): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `shellcheck install.sh`.
- **Release workflow:** keep the musl build; add `aarch64-unknown-linux-musl` (cross-compile). Produce a single `SHA256SUMS` file. Add GitHub build provenance (`actions/attest-build-provenance`).
- Publish to crates.io and npm from the same tag so versions can't drift. Add a check that `Cargo.toml`, `npm/package.json` and the git tag agree, failing the release if not.
- Release notes generated from `CHANGELOG.md`.

### P9: more platforms (after Linux is polished)

Order by user value: **macOS Apple Silicon**, then **Linux aarch64**, then **Windows** (WSL documented as the supported route first). Each needs: memory/VRAM detection in `gpu.rs`, a llama.cpp prebuilt choice in P3, an installer branch, and a CI build. Do not advertise a platform until its clean-machine test passes.

---

## 5. Ship checklist (do not tag 1.0 until all are ticked)

- [ ] Clean-container install test passes on Debian, Ubuntu, Fedora, Arch
- [ ] Fresh-machine run (no config, no llama.cpp, no model) reaches first answer with only Enter/Y presses
- [ ] Network drop mid-download resumes
- [ ] Ctrl-C in wizard, download and TUI leaves the terminal restored and writes nothing half-finished
- [ ] `NO_COLOR=1`, `TERM=dumb`, piped output, and 40-column terminal all look acceptable
- [ ] Every error path has a `→` action
- [ ] Config is `0600`; `doctor --json` and logs never contain the API key
- [ ] `--help`, `doctor`, `update` work; unknown flags rejected
- [ ] README matches reality (names, commands, platforms)
- [ ] CI green; release produces checksums + provenance; npm, crates and git tag versions equal
- [ ] Real model session recorded once end-to-end

## 6. Working rules

- One phase at a time: build + test + clippy, commit, report.
- Do not change agent behavior.
- Never guess download asset names; pin and test.