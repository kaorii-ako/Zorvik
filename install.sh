#!/bin/sh
# zorvik installer — POSIX sh. Works on Alpine, Debian, Ubuntu, Fedora, Arch.
#
#   sh install.sh                     install the latest release to ~/.local/bin
#   ZORVIK_VERSION=v0.1.2 sh install.sh   install a specific release
#   ZORVIK_INSTALL_DIR=/usr/local/bin sh install.sh
#
# Verifies sha256 before installing anything. Never overwrites a running
# config; only touches the binary.
# shellcheck disable=SC2016 # single-quoted $PATH/`zorvik` are literal user-facing text
set -eu

REPO="${ZORVIK_REPO:-kaorii-ako/zorvik}"
VERSION="${ZORVIK_VERSION:-latest}"
BIN_DIR="${ZORVIK_INSTALL_DIR:-$HOME/.local/bin}"

err() {
    printf '✗ %s\n' "$1" >&2
    shift
    [ $# -gt 0 ] && printf '   %s\n' "$1" >&2 && shift
    [ $# -gt 0 ] && printf '\n' >&2
    for action in "$@"; do
        printf '   → %s\n' "$action" >&2
    done
    exit 1
}

# --- fetcher: curl or wget, whichever exists -------------------------------
fetch() {
    # fetch <url> <dest>
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --connect-timeout 10 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        err "no downloader found" \
            "zorvik needs curl or wget to download the release." \
            "install curl, then re-run: sh install.sh"
    fi
}

command -v tar >/dev/null 2>&1 || err "tar not found" "zorvik needs tar to unpack."
command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 ||
    err "no sha256 tool found" \
        "zorvik verifies downloads with sha256 and refuses to install without one." \
        "install coreutils (sha256sum), then re-run: sh install.sh"

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

# --- platform check ---------------------------------------------------------
OS=$(uname -s)
ARCH=$(uname -m)
case "$OS" in
    Linux) ASSET_OS=linux ;;
    Darwin)
        ASSET_OS=macos
        [ "$ARCH" = "arm64" ] || [ "$ARCH" = "aarch64" ] ||
            err "Intel Macs are not supported" \
                "zorvik ships macOS builds for Apple Silicon only." \
                "build from source: cargo install --git https://github.com/$REPO" ;;
    MINGW*|MSYS*|CYGWIN*)
        err "Windows is supported through WSL" \
            "run this installer inside WSL (Ubuntu or Debian)." \
            "wsl --install, then re-run this command in the WSL terminal" ;;
    *)
        err "unsupported operating system: $OS" \
            "zorvik ships prebuilt Linux binaries." \
            "build from source: cargo install --git https://github.com/$REPO" ;;
esac

case "$ARCH" in
    x86_64|amd64) ASSET_ARCH=x86_64 ;;
    aarch64|arm64) ASSET_ARCH=aarch64 ;;
    *)
        err "unsupported architecture: $ARCH" \
            "zorvik ships prebuilt binaries for x86_64 and aarch64 only." \
            "build from source: cargo install --git https://github.com/$REPO" ;;
esac

if [ -n "${ZORVIK_RELEASE_URL:-}" ]; then
    # Test override: serve assets from an arbitrary base URL.
    BASE="$ZORVIK_RELEASE_URL"
elif [ "$VERSION" = "latest" ]; then
    BASE="https://github.com/$REPO/releases/latest/download"
else
    BASE="https://github.com/$REPO/releases/download/$VERSION"
fi
ASSET="zorvik-$ASSET_ARCH-$ASSET_OS.tar.gz"

tmp=$(mktemp -d) || err "cannot create a temp directory"
trap 'rm -rf "$tmp"' EXIT

printf '▸ downloading zorvik (%s, %s)\n' "$ASSET_ARCH" "$VERSION"

if ! fetch "$BASE/$ASSET" "$tmp/$ASSET" 2>"$tmp/dl.err"; then
    if [ "$ASSET_ARCH-$ASSET_OS" != "x86_64-linux" ]; then
        err "no $ASSET_ARCH $ASSET_OS build for this release" \
            "the release at $VERSION has no $ASSET asset." \
            "build from source: cargo install --git https://github.com/$REPO"
    fi
    err "download failed" \
        "$(head -1 "$tmp/dl.err" 2>/dev/null || echo "could not reach github.com")" \
        "check your network and re-run: sh install.sh" \
        "or download manually from https://github.com/$REPO/releases"
fi

# --- verify -----------------------------------------------------------------
fetch "$BASE/$ASSET.sha256" "$tmp/$ASSET.sha256" ||
    err "checksum download failed" \
        "the release is missing $ASSET.sha256." \
        "report it: https://github.com/$REPO/issues"

expected=$(awk '{print $1}' "$tmp/$ASSET.sha256")
actual=$(sha256_of "$tmp/$ASSET")
if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    err "checksum mismatch — not installing" \
        "expected $expected, got $actual. The download is corrupt or tampered with." \
        "retry the install; if it persists, report it: https://github.com/$REPO/issues"
fi
printf '✓ checksum OK\n'

# --- install ----------------------------------------------------------------
mkdir -p "$BIN_DIR" || err "cannot create $BIN_DIR" \
    "pick a directory you can write to: ZORVIK_INSTALL_DIR=~/bin sh install.sh"

tar xzf "$tmp/$ASSET" -C "$tmp" || err "could not unpack $ASSET" \
    "the archive looks corrupt even though the checksum matched." \
    "report it: https://github.com/$REPO/issues"

BIN="$BIN_DIR/zorvik"
mv "$tmp/zorvik" "$BIN"
chmod +x "$BIN"

printf '✓ installed %s\n' "$BIN"

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *)
        printf '\n! %s is not on your PATH.\n' "$BIN_DIR"
        printf '  add this line to your shell profile, then open a new terminal:\n\n'
        printf '      export PATH="%s:$PATH"\n' "$BIN_DIR"
        printf '  or run zorvik now:\n\n      %s/zorvik\n' "$BIN_DIR"
        ;;
esac

printf '\n▸ next: run `zorvik` to pick a backend and download a model.\n'