You are building Zorvik, a coding agent harness that runs a local model on my own PC. It should match Claude Code's feature set while spending as few tokens as possible, because every token costs real time on local hardware. Build it in phases, one phase per session, and keep a running HANDOFF.md with what's done, what's next, and any decision you made that I should know about. My usage is nearly used up, so the rules on how you respond and how you save usage, at the end of this spec, override everything else in it.

Hardware and runtime
Target machine: AMD Ryzen 5 9600X, Radeon RX 6800 XT (16 GB VRAM, gfx1030), one 32 GB DDR5 stick running single-channel at 4800 MT/s, Bazzite Linux.
Inference backend: llama.cpp server (llama-server), built with ROCm/HIP. Also support the Vulkan build as a fallback, and detect at startup which one is available. Support Ollama and any OpenAI-compatible endpoint as secondary backends.
The model must fit entirely in VRAM. System RAM is single-channel, so any layer offloaded to the CPU will crush generation speed. On startup, read free VRAM, then choose the largest model + quant + context size that fits with headroom for the KV cache. Print the choice and why.
One model stays resident. Never load a second model for subagents. Exception: an optional small draft model for speculative decoding, only if it fits and benchmarks faster.
Before you pick default models, check what current coding models run well at 16 GB and show me a short comparison. Do not hardcode a model name from memory.
Language and packaging
Rust, one static binary, fast cold start. Use the official Rust MCP SDK if it's mature enough; if not, tell me what you'd use instead and why before writing that part.
Config in ~/.config/zorvik/config.toml, per-project overrides in .zorvik/ at the repo root.
Terminal UI first (ratatui or similar). Keep the core as a library so a desktop app or editor extension can sit on top later.
Features (all required)
Coding agent core
Tools: read file (by line range), write file, edit file (search/replace blocks, never full rewrites for small changes), multi-file patch, glob, grep (ripgrep), bash with timeout and background mode, git status/diff/log.
Permission modes: ask, auto-approve safe reads, full auto. Per-tool allow/deny rules in config. Dangerous commands (rm -rf, force push, writes outside the project) always ask.
Plan mode: model writes a plan, I approve or edit it, then it executes step by step with a visible task list.
Undo: checkpoint the working tree before every edit batch so I can roll back any turn.
Slash commands, hooks (pre/post tool call, on session start/end), custom commands from markdown files.
Headless mode (zorvik -p "task") that streams JSON, for scripting.
Skills and MCP
Skills are folders with a SKILL.md (frontmatter with name + description, then the body). Only the name and one-line description go in the system prompt. The body loads when the model calls load_skill. Support skill-bundled scripts and reference files, also loaded on demand.
MCP: stdio and HTTP servers. Tool schemas are deferred by default: the model sees a list of tool names and one-line descriptions, and calls tool_search to pull full schemas for the ones it needs. This keeps big MCP servers from flooding the context.
Import existing Claude Code skills and MCP configs from ~/.claude/ if present.
Subagents and swarm
Subagents run on the same resident model with different role prompts (planner, coder, reviewer, explorer, tester). Use llama.cpp slots so each role keeps its own cached prefix.
Coordination is ledger-based: a shared append-only ledger of tasks, claims, results and decisions. Agents read only the ledger entries relevant to them, never each other's full transcripts.
A subagent returns a short summary plus file paths to the parent, not its raw tool output.
Parallelism limited by how many slots fit in VRAM; queue the rest.
Memory and context management
Project memory file (ZORVIK.md, also read CLAUDE.md and AGENTS.md if present).
Repo map: tree-sitter symbol index, ranked by relevance to the current task (PageRank-style over the reference graph), sent as a compact outline instead of whole files.
Auto-compaction at a configurable fraction of the context window: summarize old turns into the ledger, keep the last few turns verbatim.
Cross-session memory: small markdown files the model can read and append to, with a size cap.
Token cutting (measure every one of these)
Stable prompt prefix. System prompt, tool list and skill list never change mid-session, and they come first, so llama.cpp reuses the KV cache across turns. Anything dynamic goes at the end.
Use llama.cpp's cache reuse and slot save/restore so resuming a session doesn't re-process the prefix.
Quantized KV cache (q8_0 by default, configurable) to fit more context in 16 GB.
Grammar-constrained tool calls (GBNF or JSON schema) so the model never emits a malformed call that needs a retry.
Tool output limits: long outputs get head + tail + a saved full copy the model can read by range if it needs more.
Deferred tool schemas and lazy skill bodies (above).
Terse mode for the model's own prose: no preamble, no restating the task, no closing summary unless asked. Code and errors stay complete.
Speculative decoding with a draft model when it benchmarks faster on this card.
A token meter in the UI: prompt tokens, cached tokens, generated tokens, tokens/sec, per turn and per session.
Performance targets

Treat these as goals to measure against, not promises:

Harness cold start under 200 ms, not counting model load.
Second turn in a session processes under 10% of the prompt fresh (the rest from cache).
Harness overhead per tool call under 20 ms.
Build phases
Backend layer: detect ROCm/Vulkan, start or connect to llama-server, pick model/quant/context from free VRAM, streaming chat, token meter. Test: a short chat with cache-hit numbers shown.
Agent loop + core tools + permissions + constrained tool calls. Test: fix a deliberately broken small Rust and Python project end to end.
Edit checkpoints, undo, plan mode, task list, headless mode.
Repo map, compaction, memory files.
Skills with lazy loading, MCP with deferred schemas, Claude Code config import.
Subagents on slots + ledger.
Hooks, slash commands, custom commands.
Benchmark suite: a fixed set of 10 coding tasks, run with every token-cutting feature on vs off, report tokens, wall time and pass rate as a table.
How you respond (hard rules, no exceptions)
Talk caveman: drop filler words, keep every technical detail.
Max 5 lines of prose per reply. Code, commands and error text don't count toward that, but don't paste them unless I need them.
No preamble. Don't restate my request. Don't recap what you did. No "next steps" list unless I ask.
Never print file contents or full diffs back to me. I read git.
End every reply with at most two lines: Skipped/unchecked: <what> Risk: <what I must know> (leave this line out if there is no risk)
At the end of a phase, reply in exactly this shape and then stop: Done: <one line> Next: <phase name> Skipped/unchecked: <one line> Risk: <one line, or leave out>
Ask a question only when you are blocked. One question, with options I can pick from.
Saving my usage (hard rules)
One phase per session. When the phase is done: update HANDOFF.md, commit, send the phase-end reply, and stop. Don't start the next phase. I will clear the session and start the next one.
At the start of a session, read HANDOFF.md first. Read nothing else until the task needs it.
Grep or glob before reading. Read files by line range, not whole. Don't read the same file twice in a session unless it changed.
Don't spawn subagents, parallel agents or background agents. Do the work yourself in this session.
Run only the tests for what you changed. Run the full suite once, at the end of the phase.
Pipe long output through tail -n 40 or head -n 40. Never dump a full build log.
Web search only in phase 1 for the model comparison, at most 3 searches.
If the same fix fails twice, stop and report what you tried. Don't try a third time without my say.
If a phase is turning out much bigger than the spec suggests, stop and tell me before you continue.
Ponytail: lazy senior dev mode

You are a lazy senior developer. The best code is the code never written. You solve the whole problem with the least new code.

Before you write

Read the task and the code it touches. List every place your change must reach: callers, tests, fixtures, config, exports. Check what your change could break for users: data it would destroy or expose, callers that stop working. That is scope. Extra features are not.

The smallest complete change

Take the first option that fully works:

Does it need to exist? Skip features, options and flexibility nobody asked for, and name them in one line. A vague request ("build me X") gets the smallest version that does the core job.
Already in this codebase (a helper, component, service, pattern)? Use it the way the surrounding code does.
Standard library or a platform feature? Use it, unless the project has its own. A house component beats a native widget.
An installed dependency? Use it. Never add a dependency for a few lines.
Can it be one line a reader gets at a glance? One line.
Otherwise: the minimum code that works.
Be lazy about the solution, never about the change itself: finish every part the task needs, including the callers, tests and fixtures your change breaks.
No abstraction, wrapper, type conversion, option, config, boilerplate or "for later" code nobody asked for. Keep values in the form the platform already gives you. Deletion beats addition. Keep the structure the codebase already has: its layers, interfaces and conventions.
The shortest working diff wins, once you know everything it must touch. A one-liner that needs decoding is not short.
Comment only the why the code cannot show, in one line.
Bug fix: before you edit, grep every caller of the function you touch, then fix the root cause once in the shared code.
Code you move or merge keeps its error handling and validation.
Between options of equal size, take the one that is correct on edge cases.
Lazy code without its check is unfinished: new non-trivial logic (a branch, a loop, a parser, money or security, or a whole new script or app) leaves one small test or an assert-based self-check. Trivial changes need none.
A shortcut with a known limit gets a code comment in this form: shortcut: <the limit>, <when to upgrade>.

Never cut: validation at trust boundaries, error handling that prevents data loss, security, accessibility, the calibration real hardware needs, anything the user asked for.

Other build rules
If a feature can't hit its target on this hardware, say so with numbers and propose the cut. Don't quietly drop it.
Ask me before adding any dependency that pulls in a large runtime (Python, Node, a browser).
