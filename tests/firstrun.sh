#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN="$ROOT/target/release/zorvik"
if [ ! -x "$BIN" ]; then
  echo "build first: cargo build --release" >&2; exit 1
fi

PORT=${PORT:-8765}
python3 "$ROOT/tests/mock_server.py" "$PORT" >/tmp/mock_server.log 2>&1 &
MPID=$!
trap 'kill $MPID 2>/dev/null || true' EXIT
for i in $(seq 1 50); do
  if curl -sf "http://127.0.0.1:$PORT/v1/health" >/dev/null 2>&1; then break; fi
  sleep 0.1
done

H=$(mktemp -d)
trap 'kill $MPID 2>/dev/null || true; rm -rf "$H"' EXIT
export HOME="$H"

"$BIN" --version | grep -q zorvik

mkdir -p "$H/.config/zorvik"
cat > "$H/.config/zorvik/config.toml" <<CFG
backend = "openai"
url = "http://127.0.0.1:$PORT/v1"
model = "mock-model"
mode = "auto"
CFG

out=$("$BIN" -p "say ok" 2>/dev/null)
echo "$out" | grep -q '"type":"text"' || echo "$out" | grep -qi ok
echo "firstrun smoke OK"