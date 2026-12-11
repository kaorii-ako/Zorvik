# Config

Global: `~/.config/zorvik/config.toml`. Project: `.zorvik/config.toml` (overrides the global file key by key).
Setup writes the global file atomically with mode `0600` and keeps `config.toml.bak` when overwriting.

| Key | Default | Meaning |
|---|---|---|
| `backend` | `"llamacpp"` | `"llamacpp"`, `"ollama"` or `"openai"` |
| `url` | `http://127.0.0.1:8080` (`:11434` for ollama) | server URL; for llamacpp, connect if it answers, else start our own on this port |
| `model` | none | ollama/openai: model name (required). llamacpp: `"org/repo:quant"` or a `.gguf` path; none = auto-pick |
| `api_key` | none | API key sent as a bearer token |
| `api_key_env` | none | name of an environment variable holding the key; wins over `api_key` |
| `ctx` | auto | context size in tokens; with a running server, the smaller of this and the server's |
| `kv_type` | `"q8_0"` | KV cache type when zorvik starts llama-server: `f16`, `q8_0`, `q4_0` |
| `llama_server` | `[]` | extra `llama-server` paths to try before `PATH` |
| `headroom_mib` | `1024` | VRAM kept free when picking a model |
| `min_ctx` | `32768` | smallest context zorvik plans for |
| `mode` | `"reads"` | `"ask"`, `"reads"` or `"auto"`; see [safety.md](safety.md) |
| `theme` | `"auto"` | `"auto"`, `"dark"`, `"light"`, `"mono"` |
| `allow` | `[]` | rules that skip the prompt: tool name, `"bash:<prefix>"`, `"path:<substring>"` |
| `deny` | `[]` | same rule forms; deny wins over allow |
| `compact_at` | `0.75` | once a request uses this fraction of the context: drop old tool results first, then summarize old turns (user messages kept) |
| `map_tokens` | `1024` | repo map budget in tokens (also capped at 1/16 of the context); sent on the first turn and when files change; `0` = off |
| `tool_max_lines` | `80` | tool output longer than this keeps head + tail, `[N lines omitted]`, full text saved to a file |
| `tool_max_bytes` | `6000` | same, in bytes |
| `max_steps` | `60` | model calls per user turn before the turn stops |
| `claude_import` | `true` | import skills and MCP servers from Claude Code config |
| `[hooks]` | empty | `pre_tool`, `post_tool`, `session_start`, `session_end`: shell commands, 30 s each |

Example:

```toml
backend = "llamacpp"
url = "http://127.0.0.1:8080"
mode = "reads"
allow = ["bash:cargo test", "bash:cargo build"]
deny = ["path:.env"]

[hooks]
post_tool = ["cargo fmt"]
```

Environment: `NO_COLOR` turns off color, `ZORVIK_API_KEY` (or whatever `api_key_env` names) holds the key.
