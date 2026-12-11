# Zorvik TUI redesign: design spec and OpenCode plan

Written against commit `fe04551` (v0.1.2). The TUI lives in `src/tui.rs` (ratatui 0.30.2).

---

## 0. Rules for the coding agent

1. Do **one phase at a time**, in order. Stop after each and report what changed.
2. After each phase run `cargo build`, `cargo test`, `cargo clippy --all-targets`. No new warnings. Commit.
3. Do not change agent behavior: prompts, tools, permission verdicts, `-p` JSONL output, `--plain` output.
4. **Never touch `SYSTEM` in `main.rs` or the tool schemas.** The cached prompt prefix depends on them.
5. Only new dependency allowed: `unicode-width`.
6. Do not paint a global background. The user's terminal background shows through.
7. Snapshot tests compare exact strings. When a layout changes on purpose, update the expected string and check it against the mockups below. Never delete a test.
8. Mockups define layout and wording. If code and mockup disagree, follow the mockup or ask.

---

## 1. Problems in the current TUI (from reading the code)

| # | Problem | Where |
|---|---|---|
| 1 | Permission box has a fixed height of 5, so a long command can push the y/n keys out of view | `draw`, modal |
| 2 | No bracketed paste, so pasting several lines can send them one by one | `run`, `ui_loop` |
| 3 | Slash popup shows 8 rows but there are 11+ commands; the selection can move out of sight | `draw`, popup |
| 4 | Welcome box is fixed width; a long model path breaks its border | `run` |
| 5 | Status bar is cut off on narrow terminals | `draw`, status |
| 6 | Failed and successful tool calls look identical | `lines` |
| 7 | Text wraps mid-word; wide characters (CJK, emoji) overflow | `wrap` |
| 8 | Cursor can't move inside the input; long lines don't wrap | `key`, `draw` |
| 9 | Reasoning text is shown in full and drowns the answer | `lines` |
| 10 | Spinner speed is tied to redraw rate | `draw` |

---

## 2. Design: "the turn rail"

Zorvik's special feature is **per-turn undo**. So the design is built on it: a left rail carries the turn number, and that number is what you type in `/undo 2`. This is the one bold element. Everything else stays quiet.

Principles:
- No boxes around chat content. Only the input, popups and permission prompt have borders.
- Color means something. Never decoration.
- Every state has a symbol or word too, so it works without color.

### 2.1 Main screen (80 columns)

```
 zorvik  ~/code/myapp                                     qwen3.6-35b   reads

  1 │ fix the failing slugify test
    │
    │ I'll look at the test first.
    │
    │ ✓ read   test_slug.py                                         5 lines
    │ ✓ read   slug.py                                              2 lines
    │ ✓ edit   slug.py                                              +1 −1
    │ ✗ bash   python3 -m unittest                                  exit 1
    │ ✓ edit   slug.py                                              +1 −1
    │ ✓ bash   python3 -m unittest                                  14 lines
    │
    │ Fixed: repeated spaces now collapse into one dash.
    └ edited, /undo 1

  2 │ now add a test for unicode input
    │ ⠹ thinking  4s

╭──────────────────────────────────────────────────────────────────────────────╮
│ › Ask for a change, or type / for commands                                   │
╰──────────────────────────────────────────────────────────────────────────────╯
 esc stop                              ctx ▰▰▰▱▱▱▱▱ 38%  cache 86%  84 tok/s
```

Footer line of a turn: `└ edited, /undo N` when the turn changed files. No footer if nothing changed. After undo: `└ undone`, and the turn number is dimmed.

### 2.2 Expanded edit

```
    │ ▾ ✓ edit   slug.py                                            +1 −1
    │     - return s.lower().replace(" ", "-")
    │     + return "-".join(s.lower().split())
```

Show at most 40 lines, then `… 62 more lines (ctrl+o for all)`. A failed call auto-expands its last 6 output lines.

### 2.3 Permission prompt (docked above the input, replaces the popup area)

```
╭ Run this command? ───────────────────────────────────────────────────────────╮
│ cargo test --all-features                                                    │
│                                                                              │
│ y run once    n deny    a always allow bash this session                     │
╰──────────────────────────────────────────────────────────────────────────────╯
```

Dangerous variant: red border, title `Dangerous command`, no `a` option.

Rules: height grows with the wrapped command; keys are **always** visible; if the command is taller than the space, scroll the command body with ↑/↓ and show `↓ 3 more`.

Titles: `bash` → "Run this command?", `write`/`edit`/`patch` → "Change this file?", outside project → "Write outside the project", plan → "Run this plan?", other → "Allow this tool?".

### 2.4 Slash popup

```
╭──────────────────────────────────────────────────────────────╮
│ ▌/plan <task>     plan read-only, approve, run step by step  │
│  /swarm <task>    planner/coder/reviewer subagents           │
│  /undo [turn]     revert a turn's file changes               │
│                                                       1/11   │
╰──────────────────────────────────────────────────────────────╯
```

Max 8 rows, window scrolls to keep the selection visible.

### 2.5 Plan panel (width ≥ 100: right side, 34 cols)

```
 Plan  2 of 4

 ✓ Read the parser
 ▸ Add unicode handling
 · Write tests
 · Run the suite
```

Below 100 columns: one line above the input, `Plan 2/4 ▸ Add unicode handling`.

### 2.6 Empty state (replaces the welcome box; not an `Item`)

```
   ▲ zorvik 0.1.2

   model   qwen3.6-35b
   context 32768
   mode    reads (reads run, changes ask)

   Try   explain how this project is laid out
         /plan add input validation
```

Mode text: `ask` = "everything asks", `reads` = "reads run, changes ask", `auto` = "runs without asking, except dangerous calls". Long values are cut with `…` in the middle.

### 2.7 Narrow (< 60 columns)

Rail shrinks to `1│`. Header shows only the model. Status shows only `ctx 38%`.

---

## 3. Theme template (`src/tui/theme.rs`)

```rust
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy)]
pub struct Theme {
    pub accent: Color, // rail number, prompt, selection
    pub ok: Color,     // success, added lines
    pub err: Color,    // failure, removed lines, danger
    pub warn: Color,   // permission, running step
    pub muted: Color,  // metadata, reasoning, borders
    pub code: Color,   // code blocks
}

impl Theme {
    pub const TRUE: Theme = Theme {
        accent: Color::Rgb(0x7C, 0x9C, 0xF5),
        ok: Color::Rgb(0x6F, 0xBF, 0x8B),
        err: Color::Rgb(0xE0, 0x6C, 0x75),
        warn: Color::Rgb(0xD9, 0xA4, 0x4A),
        muted: Color::Rgb(0x7F, 0x86, 0x96),
        code: Color::Rgb(0x5F, 0xB3, 0xB3),
    };
    pub const ANSI: Theme = Theme {
        accent: Color::Blue, ok: Color::Green, err: Color::Red,
        warn: Color::Yellow, muted: Color::DarkGray, code: Color::Cyan,
    };
    pub const NONE: Theme = Theme {
        accent: Color::Reset, ok: Color::Reset, err: Color::Reset,
        warn: Color::Reset, muted: Color::Reset, code: Color::Reset,
    };

    /// NO_COLOR wins; COLORTERM=truecolor|24bit gets RGB; else 16 colors.
    pub fn detect() -> Theme {
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return Self::NONE;
        }
        match std::env::var("COLORTERM").as_deref() {
            Ok("truecolor" | "24bit") => Self::TRUE,
            _ => Self::ANSI,
        }
    }

    pub fn dim(&self) -> Style { Style::new().fg(self.muted) }
    pub fn title(&self) -> Style { Style::new().fg(self.accent).add_modifier(Modifier::BOLD) }
}
```

No `Color::*` anywhere outside this file. Body text uses the terminal default.

Symbols: `✓` ok, `✗` failed, `⠋…` running, `⊘` denied, `▸ ▾` collapsed/expanded, `│ └` rail.

---

## 4. Phases

### Phase 1: demo mode and module split (no visual change)

- Turn `src/tui.rs` into:
  - `src/tui/mod.rs`: `run`, `ui_loop`, `Bridge`, `Msg`, `Out`
  - `src/tui/app.rs`: `App`, `Item`, state, key and mouse handling
  - `src/tui/view.rs`: `draw` and one function per region
  - `src/tui/text.rs`: wrapping, diff, truncation
  - `src/tui/theme.rs`: section 3
  - `src/tui/demo.rs`: scripted session
- Add `zorvik --tui-demo`. Handle it in `main.rs` **before** config loading and `server::start`. It needs no model. It plays: user message, reasoning, text with a code block, read, edit, failed bash, permission prompt, plan with 3 steps.

Done when: existing 3 tests pass unchanged and the demo runs with no config file.

### Phase 2: safety and input bugs

- Permission prompt as in 2.3 (problem 1).
- Enable `EnableBracketedPaste`, handle `Term::Paste(s)` by inserting at the cursor, normalise `\r\n` and `\r` to `\n`. Disable it on exit, around `/setup`, and in a panic hook.
- While a permission prompt is open, pasted text is ignored (it must never answer `y`).
- Scrolling slash popup (problem 3).
- Restore the keyboard enhancement flags after `/setup` too.

Tests: 300-char command at 40x12 still shows the keys; paste of `"a\nb"` returns no `Out::Send`; paste during a prompt returns no reply; selecting the 11th command keeps it visible.

### Phase 3: theme and text engine

- Add `theme.rs`; `App` holds a `Theme`. Tests use `Theme::NONE`.
- Word wrap using `unicode-width`; break inside a word only if it is wider than the line. Continuation lines keep their indent.
- Light markdown: headings bold, `- ` lists with hanging indent, `` `inline` `` and fenced blocks in `code` color. Hide the fence lines and show the language dimmed. Never wrap-reflow code; hard-cut with indent.
- Replace tabs with 4 spaces and strip ANSI escapes and control characters from tool output.

Tests: CJK line fits the width; ANSI input renders as plain text; unterminated code fence does not panic.

### Phase 4: turn rail and tool rows

- In `main.rs`, add to trait `Ui` with empty defaults:
  - `fn turn_start(&mut self, n: usize) {}`
  - `fn turn_end(&mut self, n: usize, edited: bool) {}`
  - `fn undone(&mut self, n: usize) {}`
- Call them from `turn()` and the `/undo` path. The number is `ckpt.n + 1` before `agent.turn`. `edited` is true when `ckpt.turns.last()` has that number. With no checkpoints, count turns locally and never show the undo hint.
- `/plan` runs several turns for one typed message: each step gets its own rail number and shows the step text as its heading. Plain commands such as `/help` get no number.
- `Item::Tool` gains `state: Running | Ok | Failed | Denied`:
  - result starts `error: user denied` or contains `denied by config` → Denied
  - result starts `error:`, or ends with `[exit N]`, or starts `timeout after` → Failed
  - otherwise Ok
- Right-align the metadata: line count, `+a −b`, or `exit N`.
- Diff: build `Vec<(Kind, String)>` with `Kind::{File, Add, Del}` instead of guessing from the first character (a removed line starting `--` is currently colored as a header).
- Keys: `ctrl+o` expands/collapses all; Enter on empty input still toggles the last one.

Tests: one per state; rail snapshot at 80x24; undo marks the right turn.

### Phase 5: header, empty state, status, plan

- Header row (2.1), empty state (2.6), plan panel (2.5), narrow rules (2.7).
- Status: build segments with priorities and drop the lowest first: tok/s, then cache, then bar, keeping `ctx %`. Session totals move to `/cost`.
- Context bar color: muted < 70%, warn 70–89%, err ≥ 90% (also append `/compact` at ≥ 90%).
- Left side shows the current hint: `esc stop` while busy, `shift+enter newline` when typing, `/help` when idle.

Tests: snapshots at 120x30, 80x24, 40x15; no panic at 10x5.

### Phase 6: input editor and motion

- Cursor index (on char boundaries): Left, Right, Home, End, Delete, ctrl+a, ctrl+e, ctrl+w, ctrl+u. Up/Down move between lines first, then history.
- Soft-wrap input, grow up to 6 rows, scroll to keep the cursor visible.
- Reasoning collapses to `▸ thought for 4s`; click or ctrl+t to open.
- Spinner frame comes from elapsed time (`elapsed_ms / 100`).
- When scrolled up, keep the position as new text arrives and show `↓ new output (end to jump)`. `End` on empty input jumps down.

Tests: edit in the middle of multibyte text; scroll position holds during streaming.

### Phase 7: finish

- Cache wrapped lines per item; rewrap only on change or resize.
- Update the README "TUI keys" section and add a dated entry to `HANDOFF.md`.
- Manual check with `--tui-demo`: dark theme, light theme, `NO_COLOR=1`, inside tmux, 40 columns.
- Then one run against a real model. `HANDOFF.md` says the TUI has never had a live run.

---

## 5. Out of scope

Config-file themes, full markdown tables, syntax highlighting per language, a TUI version of onboarding, session saving.

---

## 6. Prompt to paste into OpenCode

```
Read TUI_PLAN.md, HANDOFF.md and src/tui.rs. Follow the rules in section 0.
Do Phase 1 only. Run cargo build, cargo test and cargo clippy, commit,
then summarise what changed and wait for me.
```

For each later phase: `Do Phase N of TUI_PLAN.md only. Same rules.` Run `cargo run -- --tui-demo` yourself between phases and tell it what looks off.
