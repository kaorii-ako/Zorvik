# Safety

## Modes

| Mode | What runs without asking |
|---|---|
| `ask` | nothing; every tool call asks |
| `reads` (default) | read-only tools (read, glob, grep, git status/diff/log, remember, load_skill, tool_search); changes and commands ask |
| `auto` | everything except dangerous calls |

Change it for one session with `/mode reads`, or set `mode` in the config.
Setup asks twice before saving `auto`.

## Always asks

These ask in every mode, even if an `allow` rule matches, and the prompt has no "always allow":

- `rm` with a recursive flag (`-r`, `-rf`, `-R`)
- `git push -f` / `--force*`
- `sudo`, `mkfs`, `dd`, `git reset --hard`, `git clean -f`, writes to `/dev/sd*`
- `write`, `edit` or `patch` on a path outside the project

Rule order: `deny` > dangerous > `allow` > mode.

## Undo

Before a turn's first change, zorvik snapshots the project into a shadow git repo at
`~/.cache/zorvik/ckpt/<hash>` (it honours `.gitignore`, skips `.zorvik/`, and never touches your `.git`).
`/undo` reverts the last turn, `/undo 2` reverts turn 2 (the number on the left rail).
Undo needs `git` installed.
