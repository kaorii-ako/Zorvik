# Zorvik handoff

## Done
- Phase 1, backend layer: `src/{config,gpu,pick,server,chat,meter}.rs` (lib) + `src/main.rs` (line REPL).
  - Config: `~/.config/zorvik/config.toml`, overridden key by key by `.zorvik/config.toml`. Keys in `src/config.rs`.
  - Backend: if `url` answers (`/health` or `/v1/models`), connect. Otherwise (llamacpp only) find llama-server
    (config `llama_server` list, then PATH), probe `--list-devices`, prefer ROCm > Vulkan > CPU, pick model+ctx
    from free VRAM (amdgpu sysfs), spawn with `-ngl 999 -fa on -ctk/-ctv q8_0 --cache-reuse 256 --jinja -np 1
    --slot-save-path ~/.cache/zorvik/slots`, wait for health, kill on exit. Log: `~/.cache/zorvik/llama-server.log`.
  - Ollama / OpenAI-compatible: `backend = "ollama" | "openai"`, `model` required, `api_key` optional.
  - Streaming chat with `cache_prompt`; reasoning shown dimmed. Token meter per turn + session (`/stats`):
    prompt, cached, fresh, generated, tok/s. llama.cpp `timings` used when present, OpenAI `usage` otherwise.
- Tests: config merge, VRAM pick, meter parsing (`cargo test`).

## Measured (2026-12-07)
- Cold start incl. backend health check: ~0.00s (`/usr/bin/time`), target <200 ms met. Release binary 5.0 MB.
- Against user's running Tandem server (Qwen3.6-35B-A3B Q4_K_M, Vulkan, partly CPU-offloaded): 24 tok/s gen;
  turn 2 cached 53/90 prompt tokens. Prompt is tiny so % is low; re-measure the <10% fresh target in phase 2
  once the tool list makes the prefix big.
- Spawn path tested: Qwen3-4B GGUF on port 8090, Vulkan, ready 3.0s, turn 2 cached 49/63, child killed on exit.
- No-fit path: 660 MiB free -> clear error.

## Model comparison (16 GB, from 2 web searches; numbers are third-party, not measured here)
| Model | Quant / size | Fits ctx | Notes |
|---|---|---|---|
| Qwen3.6-35B-A3B | UD-IQ3_XXS 13.2 GB | 64K+ | MoE 3B active, ~146 tok/s on RTX 4080; most-cited 16 GB agent pick. **Default #1** |
| gpt-oss-20b | MXFP4 ~12-14 GB | 64K+ | MoE 3.6B active, fast, good tool calls. **#2** |
| Qwen3.8-27B | UD-IQ3/Q2 ~11 GB | 32K | dense, strong, slow: 17 tok/s on 16 GB Vulkan card. **#3** |
| Devstral Small 2 24B | Q4_K_M ~15 GB | ~8K | 68% SWE-bench V, but ~1 GB left for KV: below min ctx 32K, not in catalog |
| Qwen3-4B-Instruct-2507 | Q4_K_M 2.5 GB | 32K | fallback for low free VRAM / draft-model candidate |
Catalog: `src/pick.rs` `CATALOG`, KV-per-token values are estimates (marked shortcut).

## Decisions
- One crate, lib + bin (no workspace yet). HTTP via blocking `ureq` (small, fast start); revisit when MCP needs tokio.
- Phase 1 UI is a plain line REPL, not ratatui: TUI lands with the agent loop in phase 2 so it's built once.
- Model download delegated to llama-server `-hf` (no download code).
- Rust MCP SDK question (`rmcp`) deferred to phase 5 as spec says to ask before writing that part.

## Not done / known gaps
- Draft model / speculative decoding: not wired (token-cut #8), needs a benchmark first.
- Slot save/restore calls: flag passed, restore-on-resume not implemented (phase 6 slots / resume).
- No static musl build yet (glibc dynamic). `cargo build --release` only.
- VRAM read is amdgpu-only.

## Next
Phase 2: agent loop + core tools + permissions + constrained tool calls.

## Note for user
- Your Tandem llama-server (Qwen3.6-35B Q4_K_M, ~21 GB) is running and holds ~14 GB VRAM, so it spills to
  single-channel RAM (11-24 tok/s observed). Zorvik connects to it on :8080 by default. To let Zorvik
  pick/spawn its own model, stop Tandem first or set `url` to another port.
- To use the ROCm/Vulkan build you have, set in `~/.config/zorvik/config.toml`:
  `llama_server = ["/var/home/totally-hxshino/.tandem/llamacpp/b12811-ubuntu-vulkan-x64/llama-b12811/llama-server"]`
