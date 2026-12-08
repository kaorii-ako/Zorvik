#!/usr/bin/env bash
# Benchmark: every fixture, token cutting on then off. Needs a llama-server on $URL. Prints a markdown table.
# shortcut: one model call budget per task (TIMEOUT s), sequential; parallelize when slots land.
set -u
URL=${URL:-http://127.0.0.1:8080}; TIMEOUT=${TIMEOUT:-25}
Z=$(cd "$(dirname "$0")/.." && pwd); BIN=$Z/target/release/zorvik; W=$(mktemp -d)
echo "| task | mode | prompt | cached | gen | wall s | pass |"; echo "|---|---|---|---|---|---|---|"
for mode in on off; do for f in "$Z"/tests/fixtures/*/; do
  n=$(basename "$f"); d=$W/$mode-$n; cp -r "$f" "$d"; cd "$d"; git init -q; git add -A; git -c user.name=b -c user.email=b@b commit -qm init; mkdir .zorvik
  printf 'mode = "auto"\nurl = "%s"\n' "$URL" > .zorvik/config.toml
  [ $mode = off ] && printf 'map_tokens = 0\ncompact_at = 9.0\n' >> .zorvik/config.toml
  t0=$(date +%s.%N)
  env $([ $mode = off ] && echo ZORVIK_NO_CUT=1 || echo X=1) timeout "$TIMEOUT" "$BIN" -p "Fix the bugs so the tests pass. Don't change the test files." > out.jsonl 2> err.log
  wall=$(echo "$(date +%s.%N) - $t0" | bc)
  if [ -f Cargo.toml ]; then cargo test -q >/dev/null 2>&1; else python3 -m unittest -q >/dev/null 2>&1; fi && ok=pass || ok=fail
  git diff --quiet -- 'test_*' || ok="fail (tests edited)"
  python3 -c "import json,sys
t=[json.loads(l) for l in open('out.jsonl') if l.strip()]
s=[x for x in t if x.get('type')=='step']; P=sum(x['prompt'] for x in s); C=sum(x['cached'] for x in s); G=sum(x['generated'] for x in s)
print(f'| $n | $mode | {P} | {C} | {G} | {float(sys.argv[1]):.1f} | $ok |')" "$wall"
done; done
