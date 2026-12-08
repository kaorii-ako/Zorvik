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

## Config

On first run zorvik prints the config path and the two lines you need. Create it yourself:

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
