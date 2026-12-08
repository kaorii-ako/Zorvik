#!/bin/sh
set -eu

REPO="kaorii-ako/zorvik"
BIN_DIR="$HOME/.local/bin"
BIN="$BIN_DIR/zorvik"

latest=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1)
if [ -z "$latest" ]; then
    echo "could not find latest release" >&2
    exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl -fsSL "https://github.com/$REPO/releases/download/$latest/zorvik-x86_64-linux.tar.gz" -o "$tmp/zorvik.tar.gz"
curl -fsSL "https://github.com/$REPO/releases/download/$latest/zorvik-x86_64-linux.tar.gz.sha256" -o "$tmp/zorvik.sha256"

cd "$tmp"
# verify
expected=$(awk '{print $1}' zorvik.sha256)
actual=$(sha256sum zorvik.tar.gz | awk '{print $1}')
if [ "$expected" != "$actual" ]; then
    echo "sha256 mismatch" >&2
    exit 1
fi

mkdir -p "$BIN_DIR"
tar xzf zorvik.tar.gz -C "$BIN_DIR"
chmod +x "$BIN"

echo "installed $BIN ($latest)"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "warning: $BIN_DIR is not on your PATH; add it to use zorvik" >&2 ;;
esac
