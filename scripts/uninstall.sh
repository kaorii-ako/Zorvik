#!/bin/sh
# uninstall zorvik. POSIX sh. Removes the binary and, with --purge, the config.
set -eu

BIN_DIR="${ZORVIK_INSTALL_DIR:-$HOME/.local/bin}"
BIN="$BIN_DIR/zorvik"

if [ -e "$BIN" ]; then
    rm -f "$BIN"
    printf '✓ removed %s\n' "$BIN"
else
    printf '! no zorvik binary at %s — nothing to remove\n' "$BIN"
fi

if [ "${1:-}" = "--purge" ]; then
    for dir in "$HOME/.config/zorvik" "${XDG_CACHE_HOME:-$HOME/.cache}/zorvik" ".zorvik"; do
        if [ -e "$dir" ]; then
            rm -rf "$dir"
            printf '✓ removed %s\n' "$dir"
        fi
    done
    printf 'config, models cache and checkpoints are gone.\n'
else
    printf 'config kept at ~/.config/zorvik (models and checkpoints untouched).\n'
    printf 'to remove everything too: sh uninstall.sh --purge\n'
fi