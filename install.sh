#!/bin/sh
set -eu

REPO="kaorii-ako/zorvik"
BIN_DIR="$HOME/.local/bin"
BIN="$BIN_DIR/zorvik"
BASE="https://github.com/$REPO/releases/latest/download"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl -fsSL "$BASE/zorvik-x86_64-linux.tar.gz" -o "$tmp/zorvik.tar.gz"
curl -fsSL "$BASE/zorvik-x86_64-linux.tar.gz.sha256" -o "$tmp/zorvik.sha256"

cd "$tmp"
expected=$(awk '{print $1}' zorvik.sha256)
actual=$(sha256sum zorvik.tar.gz | awk '{print $1}')
if [ "$expected" != "$actual" ]; then
    echo "sha256 mismatch" >&2
    exit 1
fi

mkdir -p "$BIN_DIR"
tar xzf zorvik.tar.gz -C "$BIN_DIR"
chmod +x "$BIN"

echo "installed $BIN"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "warning: $BIN_DIR is not on your PATH; add it to use zorvik" >&2 ;;
esac