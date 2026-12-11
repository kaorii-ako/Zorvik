# Changelog

All notable changes. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versions follow [SemVer](https://semver.org/).

## [Unreleased]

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

[Unreleased]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.2...HEAD
[0.1.2]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/kaorii-ako/Zorvik/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kaorii-ako/Zorvik/releases/tag/v0.1.0
