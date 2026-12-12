# Changelog

All notable changes. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versions follow [SemVer](https://semver.org/).

## [Unreleased]

## [0.3.0] - 2026-12-12

### Removed
- macOS and Windows support: Darwin/WSL branches in `install.sh`, the npm darwin target, Metal/Apple GPU detection and macOS llama.cpp asset picking. `docs/platforms.md` is now Linux-only.
- Finished planning docs: `SHIP_PLAN.md`, `SHIP_STATUS.md`, `POLISH_LOG.md`, `TUI_PLAN.md`, `docs/AUDIT.md`.

### Fixed
- Keys typed during startup were line-buffered and Enter arrived as ctrl+j and was lost; the terminal now stays in raw mode between the startup screen and the TUI.
- Input placeholder is shortened on narrow terminals instead of being cut off.
- Tool rows say "1 line" instead of "1 lines".

## [0.2.0] - 2026-12-11

### Added
- `zorvik --help`, subcommands `setup`, `doctor`, `models`, `update`, `version`; unknown flags exit 2 with "did you mean".
- `zorvik doctor` (`--json`): version, config, permissions, backend, GPU, model, disk, network, git, terminal.
- `zorvik setup --install-llama`: pinned prebuilt llama.cpp in `~/.local/share/zorvik`.
- Model download with resume, size/sha256 checks and a startup screen with progress.
- Setup wizard v2: arrow keys, auto-detects running servers, `api_key_env`, hidden key input, `0600` atomic write, `--yes` mode.
- `zorvik update` and `scripts/uninstall.sh`.
- In the app: `/mode`, `/doctor`, friendly backend errors with fixes.
- New TUI: turn rail with `/undo N` numbers, tool states, docked permission prompt, bracketed paste,
  plan panel, caret editing, collapsed reasoning, narrow layout, `--tui-demo`.
- Docs: backends, config, safety, troubleshooting.

### Changed
- A server that already answers on the configured URL is never managed: zorvik reads model and context from it and just connects.
- POSIX `install.sh` with platform check, sha256 verify, `ZORVIK_VERSION`, `ZORVIK_INSTALL_DIR`.

### Fixed
- Startup screen no longer hangs when the server is already running.
- Welcome box border broke on long model names.

## [0.1.2] - 2026-12-08
### Changed
- Polished TUI and onboarding; setup integrated into the TUI.

## [0.1.1] - 2026-12-08
### Fixed
- Release workflow permissions.

## [0.1.0] - 2026-12-08
### Added
- First release: agent loop, tools, per-turn undo, plan mode, swarm, full-screen TUI, release pipeline.

[Unreleased]: https://github.com/kaorii-ako/Zorvik/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/kaorii-ako/Zorvik/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kaorii-ako/Zorvik/releases/tag/v0.1.0
