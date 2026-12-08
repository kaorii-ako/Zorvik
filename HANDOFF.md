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

- Phase 4: `src/repomap.rs`, compaction in `agent.rs`, `system()` + `/map` in `main.rs`, `remember` tool in `tools.rs`.
  - Repo map: `git ls-files` -> tree-sitter-tags (Rust, Python, JS, TS/TSX; TS = JS+TS tag queries) -> graph file->file
    (ref -> def, task-mentioned names 10x) -> PageRank personalized to files/names the task mentions -> top defs
    (path, line, signature) until `map_tokens` (default 1024, 0 = off; ~2.7 chars/token estimate). Appended to each
    user turn as `<repo-map>`, never to the system prompt. `/map [task]` prints it.
  - Compaction: after a step whose prompt+gen > `compact_at` (default 0.8) x ctx, once that step's tool results are in.
    Cut = 2nd-last user turn, or inside one long turn the last assistant msg >= 4 from the end (tail never starts
    with a tool result). Summary request = msgs[..cut] + instruction, same tools -> reuses cached prefix. Summary
    appended to `.zorvik/ledger.md` and put back as `Ledger (...)` user msg (+ current task verbatim if mid-turn).
    Prior ledger at the front isn't counted as old (no re-summarizing loop). ctx = config `ctx`, else llama.cpp
    `/props` n_ctx, else `min_ctx`; spawned server uses its own ctx.
  - Project memory: ZORVIK.md, CLAUDE.md, AGENTS.md and `.zorvik/memory.md` appended to the system prompt at start.
  - Cross-session memory: `remember {note}` appends `- note` to `.zorvik/memory.md`, refuses past 4096 B. Read-only
    class (auto in "reads" mode, allowed in plan mode). Visible next session (system prompt is fixed per session).
  - Stable prefix: system (incl. memory files) + tool list built once; map, ledger, notes only after it.
    Unit test asserts compaction keeps msgs[0] byte-identical. New `Event::Note` (headless: `{"type":"note"}`).
- Tests: repo map of own repo (agent.rs ranked first for an agent task, budget held, all grammars load), cut/splice.

- Phase 8 (phases 5-7 not built yet; user jumped ahead): benchmark `tests/bench.sh` (URL, TIMEOUT env) over every
  `tests/fixtures/*` (2 old + 8 one-bug python: slugify, fizzbuzz, chunks, palindrome, wordcount, clamp, roman, median).
  Off switch: `ZORVIK_NO_CUT=1` (cache_prompt false, no output limit, no terse system line) + `map_tokens = 0`,
  `compact_at = 9.0`. Always on in both runs: stable prefix, grammar-constrained calls (server-side, no switch).

## Phase 8 bench: NOT target hardware. Run on laptop RTX 5060 8 GB (CUDA), spec target is RX 6800 XT 16 GB (ROCm/Vulkan).
## Re-run on the desktop before trusting numbers. (2026-12-08, Qwen3.5-2B Q4_K_M, CUDA build but on CPU: GPU held by strata-poly 6.5/8 GB,
## ~28 tok/s gen, ~290 tok/s prompt, `--reasoning-budget 0`, ctx 16384, 28 s cap per task to fit 10 min)
| task | mode | prompt | cached | gen | wall s | pass |
|---|---|---|---|---|---|---|
| broken-python | on | 8469 | 6453 | 474 | 28.0 | fail |
| broken-rust | on | 5786 | 4287 | 363 | 28.0 | fail |
| bug-chunks | on | 2873 | 2136 | 549 | 28.0 | fail |
| bug-clamp | on | 2881 | 2123 | 227 | 28.0 | fail |
| bug-fizzbuzz | on | 7356 | 5855 | 523 | 28.0 | fail |
| bug-median | on | 6775 | 5378 | 468 | 28.0 | fail |
| bug-palindrome | on | 8757 | 7347 | 529 | 28.0 | fail |
| bug-roman | on | 1334 | 817 | 100 | 28.0 | fail |
| bug-slugify | on | 18847 | 16741 | 580 | 28.0 | fail |
| bug-wordcount | on | 6311 | 5235 | 375 | 22.7 | pass |
| broken-python | off | 4681 | 0 | 381 | 28.0 | fail |
| broken-rust | off | 2551 | 0 | 234 | 28.0 | fail |
| bug-chunks | off | 5505 | 0 | 225 | 28.0 | fail |
| bug-clamp | off | 4322 | 0 | 361 | 28.0 | fail |
| bug-fizzbuzz | off | 3881 | 0 | 282 | 28.0 | fail |
| bug-median | off | 5185 | 0 | 172 | 28.0 | fail |
| bug-palindrome | off | 2638 | 0 | 295 | 28.0 | fail |
| bug-roman | off | 6802 | 0 | 295 | 28.0 | fail |
| bug-slugify | off | 2585 | 0 | 286 | 28.0 | fail |
| bug-wordcount | off | 4094 | 0 | 234 | 28.0 | fail |
Pass rate on 1/10, off 0/10; 19/20 hit the 28 s cap, so pass rate is mostly cap, not features. On: 76% cached overall.
Targets: cold start 0.00 s (hit, <200 ms). 2nd turn fresh 4-6% per call (hit, <10%; 2-turn REPL, 94-96% cached).
Tool overhead ~85 ms/call (wall 22.7 s - model 22.36 s, 4 calls) incl. bash test runs; harness-only not isolated.

## Phase 4 checks (2026-12-07, Tandem server ctx 32768, mode auto)
- Repo map of Zorvik ("add compaction to the agent turn loop"): 7 files, 61 lines, 1015 tokens by server
  `/tokenize` (budget 1024; chars/4 estimate had given 1456, recalibrated). 21 ms incl. process start.
- Forced compaction: broken-python, `ctx = 4000`, `compact_at = 0.5`, headless: compacted 4 msgs after step 4,
  next step continued from the ledger, `done.ok = true`, 3/3 tests pass, 6 model calls, 85% cached.
- Memory: session 1 `remember` -> `.zorvik/memory.md`; session 2 answered `make ship-it` without tools.
- Cache hit turn 2 (same session): 1371/1491 = 92% (fresh = new question + its repo map). Session total 93%.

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

- Phase 4: repo map reparses all files every turn (fine at this size; cache by mtime for big repos). Map rides on
  every user turn (~1K tokens each, compaction drops old ones). Token estimate is a fixed ratio, not the tokenizer.
  Compaction can repeat every step if the kept tail alone exceeds the threshold (huge tool outputs + tiny ctx).
  Summary call has no size guard if msgs[..cut] itself overflows ctx. Memory is per project only (no global file).
  Ledger is a plain append file; no claims/tasks schema yet (subagent phase).

## Next
Phase 5: skills (lazy), MCP (deferred schemas), Claude Code config import. Ask about rmcp before writing MCP.
(Then 6 subagents, 7 hooks/commands.) Re-run phase 8 bench on the desktop (RX 6800 XT, Vulkan/ROCm, Qwen3.6-35B-A3B, all in VRAM) with TIMEOUT=120: `URL=... TIMEOUT=120 tests/bench.sh`.

## Note for user
- `brew install ripgrep` (or dnf) so grep/glob use rg.
- Your Tandem llama-server (Qwen3.6-35B Q4_K_M, ~21 GB) is running and holds ~14 GB VRAM, so it spills to
  single-channel RAM (11-24 tok/s observed). Zorvik connects to it on :8080 by default. To let Zorvik
  pick/spawn its own model, stop Tandem first or set `url` to another port.
- To use the ROCm/Vulkan build you have, set in `~/.config/zorvik/config.toml`:
  `llama_server = ["/var/home/totally-hxshino/.tandem/llamacpp/b12811-ubuntu-vulkan-x64/llama-b12811/llama-server"]`
