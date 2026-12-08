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

- Enter send, Shift+Enter newline
- Up/Down history; Tab completes slash commands
- Esc interrupts generation; Ctrl+C twice quits
- Enter on empty input expands the last tool call
- y / n / a in the permission modal (a = always)
- PageUp/PageDown scroll chat
