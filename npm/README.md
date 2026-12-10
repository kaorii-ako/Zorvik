# zorvik

Terminal coding agent. Talks to a local or remote OpenAI-compatible model, edits code
with search/replace, runs tests, and keeps an undo history per turn.

Full docs: https://github.com/kaorii-ako/Zorvik

## Install

```sh
npm install -g zorvik-cli
```

Requires Linux x86_64. After install, run `zorvik`.

Config: `~/.config/zorvik/config.toml`
```toml
url = "http://127.0.0.1:8080"
model = "your-model-name"
```
