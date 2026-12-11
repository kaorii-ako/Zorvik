# Contributing

## Build and test

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
shellcheck install.sh scripts/uninstall.sh
```

CI runs the same commands on every push and pull request.

## Try the TUI without a model

```sh
cargo run -- --tui-demo
```

It plays a scripted session: tool calls, a failed command, a permission prompt and a plan.

## Rules

- Do not change the system prompt or tool schemas without a reason; the server's prompt cache depends on them.
- `-p` JSONL output and `--plain` output are interfaces; keep them stable.
- TUI layout changes update the snapshot tests on purpose. Never delete a test.
- Tests must not touch your real config: use a temp `HOME` / `XDG_CONFIG_HOME`.
- New `zorvik doctor` checks need a section in `docs/troubleshooting.md` (a test checks this).
- Add a line to `CHANGELOG.md` under `[Unreleased]`.

## Bug reports

Please paste `zorvik doctor` output. It never contains your API key.
