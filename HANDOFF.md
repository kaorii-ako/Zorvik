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

- Phase 8 (phases 5-7 not built yet; user jumped ahead): benchmark `tests/bench.sh` (URL, TIMEOUT, MAX_STEPS env)
  over every `tests/fixtures/*` (2 old + 8 one-bug python: slugify, fizzbuzz, chunks, palindrome, wordcount, clamp,
  roman, median). Off: `ZORVIK_NO_CUT=1` (cache_prompt false, no output limit, no terse system line) + `map_tokens = 0`,
  `compact_at = 9.0`. Always on in both runs: stable prefix, grammar-constrained calls (server-side, no switch).
- Phase 8 fix (laptop run): bench stops at tests pass (polled 2 s) / `max_steps` (new config key, default 60,
  bench 15) / TIMEOUT; table has fresh + turns; cold start = median of 20 starts in ns (old 0.00 s was
  `/usr/bin/time` 10 ms resolution). `Event::Result` carries harness time (parse, check, permit, dispatch; tool run
  and ask excluded) -> headless `tool_result.harness_us`. VRAM read: amdgpu sysfs + nvidia-smi; CUDA builds detected.

- Phase 5: `src/skills.rs`, `src/mcp.rs`, 3 tools in `tools.rs` (`load_skill`, `tool_search`, `mcp`), dispatch in
  `agent.rs`, index appended to system prompt in `main.rs`. Config key `claude_import` (default true).
  - Skills: `<dir>/<name>/SKILL.md` from `~/.claude/skills`, `~/.config/zorvik/skills`, `.claude/skills`, `.zorvik/skills`
    (later wins). Prompt gets `- name: description` (first line, 160 chars). `load_skill` returns body + list of bundled
    files with base dir; model reads/runs them with read/bash (no extra code). Frontmatter: quoted and `>`/`|` values.
  - MCP via rmcp 3.12.1 (client, child-process, streamable-http-reqwest, rustls) + tokio multi-thread runtime owned by
    `Mcp`, sync API via `block_on`. Config `mcpServers` from `.zorvik/mcp.json`, plus when importing `~/.claude.json`
    (user + `projects[<root>]`) and `.mcp.json`; `disabled: true` skipped. All servers start in parallel, 20 s each,
    failures are `WARN` lines. Deferred: prompt lists `server__tool: one line` (80 chars); `tool_search {query}` returns
    up to 5 full schemas as a tool result (exact name first, then keyword hits); `mcp {tool, args}` calls. Tool list
    sent to llama-server never changes, so the cached prefix holds; cost: no grammar on MCP args.
    Servers closed inside the runtime on drop (rmcp's own drop spawns the kill on a dying runtime -> leaked children).
  - Bench fixes: spawn/probe set `LD_LIBRARY_PATH` = binary dir + sibling dirs with libcudart (`gpu::llama_cmd`);
    `max_tokens` 4096 per call; deny rule `path:<substring>` for write/edit/patch; bench denies `path:test_`, any
    denied attempt = fail; broken-rust tests moved to `tests/test_lib.rs`; bench sets `claude_import = false`.
- Phase 6: `src/swarm.rs`, spawn loop in `server.rs`, `Agent.id` + compaction -> ledger in `agent.rs`, `--swarm` / `/swarm` in `main.rs`.
  - Roles (planner, coder, reviewer, explorer, tester) = role line appended to the shared system prompt; role i pinned
    to slot `i % slots` via `id_slot`. planner/reviewer/explorer run read-only (plan_only). Same resident model.
  - Slots: spawn tries `-np 5 -c 5*ctx --no-kv-unified` (ctx per slot), then 4..1 if llama-server exits (OOM) or
    leaves < `headroom_mib` free. External server: `/props total_slots`. Parallel tasks lock their slot's mutex =
    queue; parallelism <= slots.
  - Ledger: `.zorvik/ledger.jsonl` (was ledger.md), kinds task/claim/result/decision, ids `<run secs>.t<n>`.
    A task sees only result/decision entries of its deps (all earlier batches). Compaction writes a `decision`.
  - Flow: planner -> `N. role: step` lines (no steps -> one coder task) -> consecutive non-coder steps run in
    parallel, coder steps alone -> reviewer. Subagent returns final text (ledger copy capped 1000 chars) + paths it
    read/wrote; `/swarm` gives the main agent only that. y/N calls are refused in subagents.
  - Resume: before a run each slot restores `~/.cache/zorvik/slots/<hash(root,model)>-slot<n>.bin`; after, saves.
## Phase 6 checks (2026-12-08, laptop RTX 5060 8 GB, CUDA b12811, Qwen3.5-2B Q4_K_M spawned by zorvik on :8095)
- bug-clamp via `--swarm`: coder fixed clamp.py, tests pass in all 3 runs; tests untouched.
- One model: only zorvik's llama-server on the GPU (plus its `--list-devices` probe, 16 MiB, exits). simplexai
  service stopped first. 5 slots x 32768 fit, 5296 MiB free after load. Peak VRAM of the server: 2842 MiB.
- Per-slot hit % (whole run / first call): fresh run planner 91/0, coder 91/0, reviewer 94/65 (65% = llama.cpp
  host prompt cache, cross-slot). Resumed runs: planner 96/92 and 95/66, coder 91/89 and 93/67, reviewer 89/67 and
  94/65. Restore worked every time: n_restored = tokens saved (2463-4137 per slot, files 178-383 MB).
- Weak spots (2B model): planner never emitted a plan, kept calling refused bash until 15 steps -> fallback to a
  single coder task; reviewer hit 15 steps in 2 of 3 runs or replied empty. Swarm exit = reviewer ok.
- Phase 7: hooks (`[hooks]` in config, `tools::hooks`, wired in `agent.rs` + `main.rs`), slash + custom commands in `main.rs`.
  - Hooks: `pre_tool`, `post_tool`, `session_start`, `session_end` = lists of shell commands, run in the project root as
    `sh -c <cmd> hook <event json>` (JSON in `$1`: `event`, `tool`, `args`, post adds `output`), 30 s each, in order.
    pre_tool nonzero exit/timeout blocks the call (fail closed), runs before permissions, output -> model as error.
    post_tool nonzero exit: its output is appended to the tool result. Session hook failures are `WARN` lines.
    Swarm subagents get tool hooks too (same cfg); session hooks only in REPL and `-p`.
  - Slash: /help, /cost (= /stats), /clear (keeps system prompt + undo history), /compact (forced, same path as auto),
    plus existing /plan /swarm /undo /map /exit. Unknown `/word` is not sent to the model; `/a/path ...` is.
  - Custom: `.zorvik/commands/<name>.md` -> `/name args`, `$ARGUMENTS` replaced (else args appended); works in `-p` too.
    /help lists them with their first line.
- Tests: `pre_hook_blocks_one_path`. Live e2e (Qwen3.5-9B Q4_K_M, spawned, :8091): `-p "/note hello zorvik"` ->
  notes.txt written, write secret.txt blocked by pre hook, post hook logged 2 calls, session start/end ran.
## Phase 5 checks (2026-12-08, laptop, Tandem Qwen3.5-2B Q4_K_M on :8080, CUDA, mode auto, map off)
- CUDA spawn fix: zorvik spawned b12811 CUDA build (probe now says Cuda); nvidia-smi: its llama-server pid on GPU
  1470 MiB, 147 tok/s. Before: no devices listed -> CPU.
- Bench hangs root cause: not bash (timeout kills fine). Model streamed 9K+ tokens of looping text in one call
  (51K / 34K chars, no tool call) until the 120 s kill. With the 4096 cap: bug-roman 9 s, broken-rust 29 s.
- Test-file deny live: model called write test_roman.py -> `error: write denied by config`, file untouched.
- Skills, 10 installed (copies of ~/.claude/skills): prompt 1439 tokens with none, 1884 with 10 (+445 index),
  3038 after one `load_skill emil-design-eng` (+1154 body). Body tokens only after the call.
- MCP, kicad (stdio, node, 229 tools): index adds 6236 prompt tokens (1439 -> 7675) vs 63636 tokens for full
  schemas (llama.cpp /tokenize). No schema in prompt; `tool_search kicad__list_tool_categories` -> 354 B schema,
  `mcp` call -> 3079 B result, model answered "board", `done.ok`. Connect 0.2-0.5 s.
- Claude import live: freecad 18 tools + kicad 229 connect in 0.5 s; linear-server (HTTP) reaches server, "Auth
  required" (no OAuth); polyph fails "connection closed" after 10.1 s (broken for Claude Code too) -> startup 10 s.
  No MCP children left after exit.
- rmcp question: rmcp builds and covers stdio + HTTP client -> used. Release binary 5.0 MB -> 17.3 MB
  (tokio + reqwest + rustls). Cold start with no MCP config 3.8 ms median.
## Phase 8 bench (2026-12-08, laptop: RTX 5060 Max-Q 8 GB, CUDA llama.cpp b12811, TIMEOUT=120, 15 turns)
Model Qwen3.5-2B Q4_K_M, `--reasoning-budget 0`, ctx 32768, q8_0 KV. VRAM: 7787 MiB free; weights 1221 + KV/compute
~463 = 1684 MiB on CUDA0, -ngl 999, nothing on CPU. ~84 tok/s gen, ~5800 tok/s prompt.
Chosen because Qwen3.5-9B Q4_K_M (5417 MiB, best coding fit; gemma-4-12b Q4_K_M 6792 > 6763 budget) download ran
at 0.4 MiB/s; user picked "bench 2B now". 9B partial at ~/llm/Qwen3.5-9B-GGUF/*.part (`curl -C -` resumes).
cold start median: 3.7 ms
| task | mode | prompt | cached | fresh | gen | turns | wall s | pass |
|---|---|---|---|---|---|---|---|---|
| broken-python | on | 106744 | 96110 | 10634 | 7495 | 15 | 62.4 | fail |
| broken-rust | on | 3268 | 2124 | 1144 | 128 | 2 | 121.8 | fail |
| bug-chunks | on | 9618 | 7773 | 1845 | 764 | 5 | 8.4 | pass |
| bug-clamp | on | 4757 | 3664 | 1093 | 702 | 3 | 8.4 | pass |
| bug-fizzbuzz | on | 23832 | 21139 | 2693 | 1490 | 9 | 14.6 | pass |
| bug-median | on | 43814 | 38497 | 5317 | 3219 | 13 | 29.2 | pass |
| bug-palindrome | on | 31121 | 29282 | 1839 | 773 | 15 | 8.3 | fail |
| bug-roman | on | 8495 | 5238 | 3257 | 2569 | 4 | 120.8 | fail |
| bug-slugify | on | 32838 | 30428 | 2410 | 1084 | 15 | 14.6 | fail |
| bug-wordcount | on | 4498 | 3607 | 891 | 359 | 3 | 4.2 | pass |
| broken-python | off | 64882 | 0 | 64882 | 2490 | 14 | 120.6 | fail |
| broken-rust | off | 52313 | 0 | 52313 | 1403 | 15 | 22.6 | fail |
| bug-chunks | off | 45001 | 0 | 45001 | 1584 | 15 | 25.0 | fail |
| bug-clamp | off | 103745 | 0 | 103745 | 1954 | 15 | 35.3 | fail |
| bug-fizzbuzz | off | 60508 | 0 | 60508 | 2518 | 15 | 37.5 | fail |
| bug-median | off | 19179 | 0 | 19179 | 2969 | 7 | 29.2 | fail (tests edited) |
| bug-palindrome | off | 36654 | 0 | 36654 | 1381 | 15 | 18.7 | fail |
| bug-roman | off | 14545 | 0 | 14545 | 942 | 7 | 12.6 | pass |
| bug-slugify | off | 52999 | 0 | 52999 | 2438 | 15 | 40.0 | fail |
| bug-wordcount | off | 39809 | 0 | 39809 | 1802 | 15 | 29.3 | fail |
harness per tool call: median 56 us, max 130 us, n=247
Pass: on 5/10, off 1/10 (+1 off edited tests). On: 86% cached. broken-rust/bug-roman "on" hung to 120 s with 2-4
turns: a tool call blocked (bash default timeout 120 s), not investigated.
Targets: cold start 3.7 ms median (hit, <200 ms). Harness/tool call median 56 us, max 130 us (hit, <20 ms).
2nd turn fresh 11.7% (377/3211 over 2 calls; first call 16%) (missed, <10%): tiny 1.5K prefix, so the new question
dominates; Qwen3.5 is hybrid (recurrent layers), llama.cpp disables cache_reuse for it.
Laptop notes: GPU is held by simplexai `localmodels-e35495bb-inkling-2-mini-q3-poly-18100` user service (6.5 GB),
stop with `systemctl --user stop ...` (comes back on reboot). CUDA llama-server needs
`LD_LIBRARY_PATH=<tandem>/cudart-llama-b12811-bin-ubuntu-cuda-13.5-x64:<llama dir>` or it lists no devices (CPU).
Zorvik's own spawn doesn't set that, and CATALOG has no 8 GB coding pick besides Qwen3-4B.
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
- MCP: rmcp (builds, has stdio + streamable HTTP client). Deferred MCP calls go through one fixed `mcp` tool, not by
  adding schemas to the tool list, so the cached prefix survives tool_search.

## Not done / known gaps
- Draft model / speculative decoding: not wired (token-cut #8), needs a benchmark first.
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

- Phase 5: MCP HTTP: only `headers.Authorization` passed, no OAuth (linear needs it), no legacy SSE transport.
  No `${VAR}` expansion in MCP config. A slow/broken server delays startup up to 20 s (connect is blocking, parallel).
  Big servers still cost ~27 tokens per tool in the index (kicad 6.2K); names-only or per-server summary if that
  hurts. MCP calls in "reads" mode ask (not read-only). Skill file list uncapped. resources/prompts not supported.
  Generation cap 4096 is fixed. `path:` deny doesn't see bash writes (bench catches them via git diff).
- Phase 6: no `agent` tool for the main model to spawn subagents (only `/swarm` / `--swarm`). Planner output is not
  grammar-constrained; read-only roles still see bash in the tool list (kept for a shared prefix) and loop on it
  with small models. Slot files never pruned (~0.8 GB per project). Restore is unconditional if a file exists, even
  after the system prompt changed (llama.cpp just misses). Slot-count retry reloads weights. Subagents get no
  skills/MCP. Parallel coders never run (coder steps are serialized).
- Phase 7: hooks have no `matcher` (each hook sees every tool; filter on `$1` in the script). Hook stdin is null.
  Custom commands: no frontmatter/arguments spec, project dir only (no ~/.config or .claude/commands import).
  /clear doesn't reset the token meter. /compact on a 1-turn chat may find nothing to cut.
## Next
Re-run phase 8 bench on the laptop with the CUDA spawn fix and Qwen3.5-9B Q4_K_M (downloaded:
`~/llm/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf`), and on the desktop (RX 6800 XT) with TIMEOUT=120.

## Note for user
- `brew install ripgrep` (or dnf) so grep/glob use rg.
- Your Tandem llama-server (Qwen3.6-35B Q4_K_M, ~21 GB) is running and holds ~14 GB VRAM, so it spills to
  single-channel RAM (11-24 tok/s observed). Zorvik connects to it on :8080 by default. To let Zorvik
  pick/spawn its own model, stop Tandem first or set `url` to another port.
- To use the ROCm/Vulkan build you have, set in `~/.config/zorvik/config.toml`:
  `llama_server = ["/var/home/totally-hxshino/.tandem/llamacpp/b12811-ubuntu-vulkan-x64/llama-b12811/llama-server"]`

## Phase 9: TUI + release (2026-12-08)
- Full-screen TUI (ratatui 0.30 + crossterm) default on a terminal; `--plain` keeps line REPL; `-p` and `--swarm` unchanged.
- Chat pane scrolls, streams tokens live, markdown code blocks highlighted; tool calls collapse to one line (name + summary), Enter/click expands output; edit/write/patch diffs colored.
- Input box multi-line (Shift+Enter newline, Enter send), history Up/Down; slash popup autocomplete (built-in + .zorvik/commands); permission modal y/n/a; plan task list side panel; status bar model/mode/ctx%/cached%/tok/s/session tokens; Esc interrupts; Ctrl+C twice quits.
- Reuses existing Event enum and agent loop; TUI only renders events and sends input. CANCEL atomic in chat.rs.
- Tests: 3 TestBackend snapshot tests (chat+tool, permission modal, slash popup) pass.
- Release: `--version` prints Cargo version; static musl build via rustls/ring (no aws-lc); release.yml on v* tag; install.sh; README.md; version 0.1.0.
- Skipped: live TUI run (no local model available); musl build not verified locally (CI).
- Release published as v0.1.1 (v0.1.0 failed on token permissions; root cause fixed).

## Phase 10: packaging, onboarding (2026-12-08)

- Repository made public; released v0.1.1 (tarball + sha256).
- crates.io: `zorvik` 0.1.0; npm: `zorvik-cli` 0.1.0 (installs `zorvik`), Linux x86_64 only.
- install.sh + .github/workflows/release.yml (musl via rustls/ring).
- Onboarding wizard in `src/onboard.rs`: stdin prompts, backend selection (local/ollama/openai), GPU/VRAM detection,
  auto-pick, manual id, HuggingFace GGUF search with file sizes, config writing, overwrite confirm.
- First run: `main.rs` detects missing config and runs onboard if stdin is a terminal; `--setup` forces it.
- `/setup` (plain mode) and `/models <query>` commands. `/setup` in the TUI points to `zorvik --setup`.
- Local backend onboarding now offers to download + verify the model immediately (server::start), with a connection
  test for remote backends.
- MIT license + crate/npm metadata.
- Known gaps: onboarding is CLI/stdin, not a TUI widget; npm is Linux x86_64 only; no live model/TUI run performed.

## TUI redesign (2026-12-11)

- TUI redesign phases 1-7: `src/tui/{mod,app,view,text,demo}.rs`, theme in `src/style.rs`, `--tui-demo`.
- Turn rail with undo numbers, tool states (✓ ✗ ⊘ spinner), docked permission prompt, bracketed paste,
  scrolling slash popup, header/status/plan panel, narrow layout, caret editing, soft-wrapped input,
  collapsed reasoning, scroll hold, per-item wrap cache for text.
- Checked in a pty with `--tui-demo` (80x24, 40x15, NO_COLOR) and against a running llama-server on :8080.

## 0.3.0 cleanup (2026-12-12)

- Linux-only: macOS/Windows code, installer branches, npm target and docs removed.
- Live TUI run against llama-server :8080 (Qwen4-35B-A3B) fixed `bug-clamp`, `/undo 1` reverted it.
- Fixed: Enter typed during startup was lost (terminal left cooked mode between boot and TUI).
