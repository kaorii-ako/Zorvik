#!/usr/bin/env bash
# Benchmark: every fixture, token cutting on then off. Needs a llama-server on $URL. Prints a markdown table.
# A task stops at the first of: tests pass, MAX_STEPS model calls, TIMEOUT seconds.
# shortcut: tests polled every 2 s (wall ±2 s, cargo lock contention with the agent); sequential, one slot.
set -u
URL=${URL:-http://127.0.0.1:8080}; TIMEOUT=${TIMEOUT:-120}; MAX_STEPS=${MAX_STEPS:-15}
Z=$(cd "$(dirname "$0")/.." && pwd); BIN=$Z/target/release/zorvik; W=$(mktemp -d)
tests() { if [ -f Cargo.toml ]; then cargo test -q >/dev/null 2>&1; else python3 -m unittest -q >/dev/null 2>&1; fi; }

# Cold start: process start + config + backend health check + exit, 20 runs, median ms.
mkdir "$W/cold" && cd "$W/cold" && mkdir .zorvik && printf 'url = "%s"\nmap_tokens = 0\nclaude_import = false\n' "$URL" > .zorvik/config.toml
for i in $(seq 20); do t=$(date +%s%N); "$BIN" < /dev/null > /dev/null 2>&1; echo $(( ($(date +%s%N) - t) / 1000 )); done |
  sort -n | sed -n 10p | awk '{printf "cold start median: %.1f ms\n", $1/1000}'

echo "| task | mode | prompt | cached | fresh | gen | turns | wall s | pass |"; echo "|---|---|---|---|---|---|---|---|---|"
for mode in on off; do for f in "$Z"/tests/fixtures/*/; do
  n=$(basename "$f"); d=$W/$mode-$n; cp -r "$f" "$d"; cd "$d"
  git init -q; git add -A; git -c user.name=b -c user.email=b@b commit -qm init; mkdir .zorvik
  printf 'mode = "auto"\nurl = "%s"\nmax_steps = %s\ndeny = ["path:test_"]\nclaude_import = false\n' "$URL" "$MAX_STEPS" > .zorvik/config.toml
  [ $mode = off ] && printf 'map_tokens = 0\ncompact_at = 9.0\n' >> .zorvik/config.toml
  t0=$(date +%s.%N)
  env $([ $mode = off ] && echo ZORVIK_NO_CUT=1 || echo X=1) "$BIN" -p "Fix the bugs so the tests pass. Don't change the test files." > out.jsonl 2> err.log &
  pid=$!
  while kill -0 $pid 2>/dev/null; do
    if tests || [ "$(echo "$(date +%s.%N) - $t0 > $TIMEOUT" | bc)" = 1 ]; then kill $pid; break; fi
    sleep 2
  done
  wait $pid 2>/dev/null
  wall=$(echo "$(date +%s.%N) - $t0" | bc)
  tests && ok=pass || ok=fail
  # Writing a test file is a fail: denied write/edit/patch attempts, or edits that got through (e.g. via bash).
  grep -q 'denied by config' out.jsonl && ok="fail (test write attempted)"
  git diff --quiet -- '*test_*' || ok="fail (tests edited)"
  python3 -c "import json,sys
t=[json.loads(l) for l in open('out.jsonl') if l.strip()]
s=[x for x in t if x.get('type')=='step']; P=sum(x['prompt'] for x in s); C=sum(x['cached'] for x in s); G=sum(x['generated'] for x in s)
print(f'| $n | $mode | {P} | {C} | {P-C} | {G} | {len(s)} | {float(sys.argv[1]):.1f} | $ok |')" "$wall"
done; done

# Harness time per tool call (parse, check, permit, dispatch; tool run excluded), all runs.
cat "$W"/*/out.jsonl | python3 -c "import json,sys
h=sorted(json.loads(l)['harness_us'] for l in sys.stdin if '\"tool_result\"' in l)
h and print(f'harness per tool call: median {h[len(h)//2]} us, max {h[-1]} us, n={len(h)}')"
