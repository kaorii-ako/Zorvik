# Backends

Zorvik talks to one model server through the OpenAI chat API. Pick one of three backends.
Config lives in `~/.config/zorvik/config.toml`; a project's `.zorvik/config.toml` overrides it key by key.

## llama.cpp (default)

```toml
backend = "llamacpp"
url = "http://127.0.0.1:8080"
model = "unsloth/Qwen3-8B-GGUF:Q4_K_M"   # optional: "org/repo:quant" or a .gguf path
```

- If `url` already answers, zorvik connects and never starts, downloads or installs anything.
  It reads the context size from `/props` and the model name from `/v1/models`.
  `ctx` in the config can only lower the context, never raise it above the server's.
- If nothing answers, zorvik finds `llama-server` (config `llama_server` list, then `PATH`, then
  `~/.local/share/zorvik/llama.cpp`), downloads the model with resume, starts the server on that
  port and stops it on exit. Log: `~/.cache/zorvik/llama-server.log`.
- No `llama-server`? `zorvik setup --install-llama` downloads a pinned prebuilt build (Vulkan or CPU).
- No `model`? Zorvik picks one that fits your free VRAM.

## Ollama

```toml
backend = "ollama"
url = "http://127.0.0.1:11434"
model = "qwen3:8b"
```

`model` is required. Zorvik never pulls models for Ollama; run `ollama pull <model>` first.

## OpenAI-compatible API

```toml
backend = "openai"
url = "https://api.example.com/v1"
model = "model-name"
api_key_env = "ZORVIK_API_KEY"   # read the key from this environment variable
```

`model` is required. Prefer `api_key_env` so the key never touches disk. If you use `api_key`
instead, keep the file at mode `0600` (setup does this; `zorvik doctor` warns otherwise).

## Non-interactive

```sh
zorvik setup --yes --backend openai --url https://api.example.com/v1 --model model-name --mode reads
```
