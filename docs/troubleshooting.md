# Troubleshooting

Run `zorvik doctor` first. Each section below matches one line of its output.
A test (`doctor::tests::troubleshooting_covers_every_check`) fails if a check is missing here.
Please paste the full `zorvik doctor` output when you report a bug.

## zorvik

Shows the version and platform. Never fails. Old version? `zorvik update`.

## config

`✗ config` means the TOML did not parse. Fix the syntax shown in the message, or delete
`~/.config/zorvik/config.toml` to fall back to defaults, then run `zorvik setup`.

## config perms

`! config perms 0644` means other users can read your config (and any `api_key` in it).

→ `chmod 600 ~/.config/zorvik/config.toml`

Better: use `api_key_env = "ZORVIK_API_KEY"` so the key is never written to disk.

## backend

- `✗ llama-server not found` → `zorvik setup --install-llama`, or `zorvik setup` to use Ollama or an API.
- `✗ no server answering at <url>` → start your Ollama/API server, or fix `url` in the config.
- `✗ unknown backend` → set `backend = "llamacpp" | "ollama" | "openai"`.
- `✓ … already running, not managed` means zorvik will connect to your server and never start or stop it.

## gpu

`! no AMD/NVIDIA GPU seen` means llama.cpp will run on the CPU. It works, but slowly.
Check that your GPU driver is loaded (`/sys/class/drm`, `nvidia-smi`).

## model

`! … not found locally; will be downloaded on first run` is normal before the first run.
Downloads resume: if one stops, run `zorvik` again.

## disk

`! … free — a model may not fit`: models are 5–25 GB. Free space in `~/.cache`.

## network

`! huggingface.co unreachable` only matters when downloading or searching models.
Check your connection or proxy; a cached model still works offline.

## git

`! git not found`: `/undo` and the repo map need `git`. Install it with your package manager.

## terminal

- `! no truecolor` means colors look flatter. Set `COLORTERM=truecolor` if your terminal supports it.
- `Shift+Enter may not arrive — use Alt+Enter instead`: your terminal does not report Shift+Enter.

## Other problems

- **Context is full**: `/compact`, or `/clear` to start over.
- **Slow first answer**: the model is loading or processing the prompt; the status bar shows tok/s once it streams.
- **Colors wrong**: `NO_COLOR=1 zorvik` or `/theme mono`.
