# Zorvik

A terminal coding agent for local and remote models. It reads your code, edits it with
search/replace, runs your tests, and lets you undo any turn with `/undo N`.

![zorvik demo](docs/demo.gif)

<sub>Recorded from `docs/demo.tape` with [VHS](https://github.com/charmbracelet/vhs) (`vhs docs/demo.tape`). It plays `zorvik --tui-demo`, which needs no model.</sub>

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/kaorii-ako/Zorvik/master/install.sh | sh
```

Linux x86_64 (Windows: inside WSL, see [docs/platforms.md](docs/platforms.md)). Pin a version with `ZORVIK_VERSION=v0.1.2`, pick a folder with `ZORVIK_INSTALL_DIR=...`.
The installer checks the sha256 before installing. Other ways:

```sh
npm install -g zorvik-cli     # same binary, installs the `zorvik` command
cargo install zorvik          # build from crates.io
```

Update: `zorvik update`. Uninstall: `sh scripts/uninstall.sh` (`--purge` also removes config, cache and checkpoints).

## First run

```sh
cd your-project
zorvik
```

The first run opens setup: pick a backend (llama.cpp, Ollama or any OpenAI-compatible API),
a model and a safety mode. If a server already answers on the configured URL, zorvik just
connects; it never starts, downloads or installs anything in that case.

No `llama-server`? Setup offers to download a prebuilt llama.cpp into `~/.local/share/zorvik`.
Model downloads show size, speed and ETA, and resume if interrupted.

Something wrong? Run `zorvik doctor`.

## What it can do

- **Edit and test**: read, write, search/replace edit, multi-file patch, glob, grep, bash, git status/diff/log.
- **Undo per turn**: every turn that changes files gets a number on the left rail; `/undo 2` reverts it.
  Your own `.git` is never touched.
- **Plan first**: `/plan <task>` plans read-only, asks you to approve, then runs step by step.
- **Swarm**: `/swarm <task>` runs planner, coder and reviewer subagents.
- **Safety modes**: `ask`, `reads` (default) or `auto`. Dangerous commands always ask. See [docs/safety.md](docs/safety.md).
- **Long sessions**: `/compact` (also automatic near the context limit), repo map, token and cache stats in `/cost`.
- **Extensible**: project slash commands in `.zorvik/commands/*.md`, hooks, MCP servers, skills.
- **Headless**: `zorvik -p "task"` prints JSONL for scripts and CI.

## Privacy

No telemetry. Your files stay on your machine. Zorvik only talks to:

- the backend you configured (local llama.cpp/Ollama, or the API URL you set),
- Hugging Face, when you search for or download a model,
- GitHub, when you install llama.cpp or run `zorvik update`,
- MCP servers you configure yourself.

## Run

```sh
zorvik             # TUI (default on a terminal)
zorvik --plain     # line-by-line, no TUI
zorvik -p "task"   # one task, JSONL on stdout
zorvik doctor      # check the install (--json for scripts)
zorvik models qwen # search Hugging Face for GGUF models
zorvik --help
```

Non-interactive setup (CI, scripts):

```sh
zorvik setup --yes --backend ollama --url http://127.0.0.1:11434 --model qwen3:8b --mode reads
```

## TUI keys

| Key | Does |
|---|---|
| Enter / Shift+Enter (or Alt+Enter) | send / newline |
| Left Right Home End Delete | move and edit inside the input |
| Ctrl+A / Ctrl+E | start / end of line |
| Ctrl+W / Ctrl+U | delete word / delete to line start |
| Up / Down | move between input lines, then history |
| Tab | complete a slash command |
| Esc | stop generation |
| Ctrl+C twice | quit |
| Ctrl+O | expand or collapse all tool calls |
| Ctrl+T | open or close the last reasoning block |
| Enter on empty input, or click | expand the last tool call / the clicked one |
| y / n / a | permission prompt: run once, deny, always allow (no `a` for dangerous commands) |
| PageUp / PageDown, mouse wheel | scroll; End on empty input jumps to the newest output |

`zorvik --tui-demo` plays a scripted session with no model or config.

## Slash commands

`/plan` `/swarm` `/undo [turn]` `/compact` `/clear` `/cost` `/status` `/model` `/mode [ask|reads|auto]`
`/doctor` `/setup` `/models <q>` `/map` `/theme` `/help` `/exit`

## More

- [docs/backends.md](docs/backends.md): llama.cpp, Ollama, OpenAI-compatible
- [docs/platforms.md](docs/platforms.md): Linux, WSL, aarch64, macOS
- [docs/config.md](docs/config.md): every config key
- [docs/safety.md](docs/safety.md): modes, dangerous commands, undo
- [docs/troubleshooting.md](docs/troubleshooting.md): every `zorvik doctor` problem and its fix
- [CHANGELOG.md](CHANGELOG.md), [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md)

MIT license.
