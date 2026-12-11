# Zorvik

A terminal coding agent. Talks to a local or remote OpenAI-compatible model, edits code
with search/replace, runs tests, and keeps an undo history per turn.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/kaorii-ako/zorvik/master/install.sh | sh
```

Or with npm:

```sh
npm install -g zorvik-cli
```

Or with cargo:

```sh
cargo install zorvik                  # from crates.io
cargo install --git https://github.com/kaorii-ako/zorvik
```

## Setup

On first run (or any time) zorvik runs an interactive wizard:

```sh
zorvik --setup
```

It detects your GPU, recommends a model that fits your VRAM, lets you search HuggingFace
for a GGUF (`/models <query>` inside the app does the same), and writes `~/.config/zorvik/config.toml`.
For a local backend it can download and verify the model immediately (llama.cpp fetches the GGUF).
You can re-run it later with `/setup` (plain mode) or `zorvik --setup`.

Config file (created by the wizard, or by hand):

`~/.config/zorvik/config.toml`

```toml
url = "http://127.0.0.1:8080"
model = "your-model-name"
```

Optional: `mode = "ask" | "reads" | "auto"` (default `reads`).

## Run

```sh
zorvik          # TUI (default on a terminal)
zorvik --plain  # line REPL
zorvik -p "task" # one-shot, JSONL on stdout
zorvik --version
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
