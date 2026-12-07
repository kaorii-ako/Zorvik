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

- Phase 2, agent loop: `src/agent.rs` (loop, permissions), `src/tools.rs` (tools, output limit), `chat.rs` sends
  `tools` and collects streamed `tool_calls`. REPL in `main.rs` now drives the agent; `/stats` shows tool + malformed calls.
  - Tools: read (line range), write, edit (search/replace, each block must match once), patch (multi-file, all or
    nothing), glob (`rg --files`, fallback `find`), grep (`rg`, fallback `grep -rnIE`), bash (timeout, default 120s;
    background -> log path), git status/diff/log (fixed arg sets, no free-form git args).
  - Constrained calls: tool JSON schemas go to llama-server (`--jinja`), which builds a lazy grammar from them.
    Malformed = bad JSON args, unknown tool, missing required field, or a raw `<tool_call>` left in text.
  - Output limit: >120 lines or >8000 B -> head 40 + tail 40 + full copy in `~/.cache/zorvik/out/`, readable by range.
  - Permissions: config `mode = "ask" | "reads" (default) | "auto"`, `allow`/`deny` = tool names or
    `"bash:<prefix>"`. Order: deny > dangerous (always ask) > allow > mode. Dangerous: rm -r*, push -f/--force*,
    sudo, mkfs, dd, reset --hard, clean -f, writes outside the project (lexical path check).
- Fixtures: `tests/fixtures/broken-rust` (3 bugs, `cargo test`), `tests/fixtures/broken-python` (3 bugs, `python3 -m unittest`).

- Phase 3: `src/checkpoint.rs` (undo), plan mode + headless in `main.rs`, `plan_steps` + checkpoint hooks in `agent.rs`.
  - Undo: shadow git repo `~/.cache/zorvik/ckpt/<hash of root>` (own index, `.gitignore` honoured, `.zorvik/` excluded,
    project `.git` untouched). Tree snapshot before a turn's first edit batch (any non-read-only call) + at turn end.
    `/undo [n]` reverse-applies only turn n's diff (`git apply -R`), so later turns/user edits stay; overlapping
    later edits make it fail atomically. Model gets a note that turn n was reverted. Prompt shows next turn number.
  - Plan mode: `/plan <task>` -> read-only turn (write/edit/patch/bash refused with an error, tool list unchanged so
    the cache prefix holds) -> numbered steps parsed -> `[y]es / [e]dit ($VISUAL/$EDITOR) / [N]o` -> one turn per
    step with a `[x]/[>]/[ ]` task list on stderr. Each step is its own undoable turn.
  - Headless: `zorvik -p "task"`: one turn, JSONL on stdout: `text`, `reasoning`, `tool_call`, `tool_result`,
    `step` (tokens), `denied` (calls needing y/N are refused), `done` (totals, ok, error). Logs stay on stderr.
- Tests: checkpoint undo of a middle turn incl. same-file edits, plan parsing.

## Phase 3 checks (2026-12-07, same Tandem server, mode auto)
- 3-turn live session (a.txt, b.txt, c.txt), `/undo 2` -> a.txt + c.txt left, b.txt gone. Same-file overlap case in unit test.
- Headless fix of a 1-bug python file: 99 lines, all parse as JSON, `done.ok = true`, file fixed, 4 model calls, 85% cached.
- `/plan` 2-step task approved with `y`: both steps ran, task list rendered, 88% cached.

## Phase 2 end-to-end (2026-12-07, Qwen3.6-35B-A3B Q4_K_M on Tandem server, mode auto)
Run: copy fixture to scratch, `git init`, `.zorvik/config.toml` with `mode = "auto"`, pipe one prompt into `zorvik`.
| Fixture | Result | Model calls | Tool calls | Malformed | Prompt / cached | Gen | Wall (model) |
|---|---|---|---|---|---|---|---|
| broken-rust | 3/3 fixed, tests untouched | 5 | 4 | 0 | 10539 / 7589 (72%) | 719 | 39.5 s |
| broken-python | 3/3 fixed, tests untouched | 5 | 6 | 0 | 10292 / 8264 (80%) | 1017 | 47.3 s |
Per-call cache hit climbs 70% -> 96% within a turn (tool list ~1.1K tokens in the stable prefix).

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

- Phase 2: TUI (ratatui) still not built; line REPL drives the agent. Ask prompt is a y/N line read.
- ripgrep isn't installed on this machine; grep/glob fall back to grep/find (fallback ignores `glob` and .gitignore).
- Background bash children aren't reaped or listed (no kill tool). Symlinks can escape the outside-project check.
- No automated e2e script; the run above is manual. `ask`/`reads` modes covered by unit test only, not a live run.

- Phase 3: undo history is per session (in memory); shadow repo objects never pruned. Plan `[e]dit` not run live
  (needs a TTY editor). Headless has no plan mode and no stdin prompt. Plan task list is harness-driven, no model todo tool.

## Next
Phase 4: repo map, compaction, memory files.

## Note for user
- `brew install ripgrep` (or dnf) so grep/glob use rg.
- Your Tandem llama-server (Qwen3.6-35B Q4_K_M, ~21 GB) is running and holds ~14 GB VRAM, so it spills to
  single-channel RAM (11-24 tok/s observed). Zorvik connects to it on :8080 by default. To let Zorvik
  pick/spawn its own model, stop Tandem first or set `url` to another port.
- To use the ROCm/Vulkan build you have, set in `~/.config/zorvik/config.toml`:
  `llama_server = ["/var/home/totally-hxshino/.tandem/llamacpp/b12811-ubuntu-vulkan-x64/llama-b12811/llama-server"]`
