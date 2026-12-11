#!/bin/sh
# Fails unless Cargo.toml, npm/package.json and (if given) the git tag name the same version.
set -eu
cargo=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
npm=$(sed -n 's/^  "version": "\(.*\)",/\1/p' npm/package.json | head -n 1)
tag=${1:-}
printf 'Cargo.toml %s, npm %s, tag %s\n' "$cargo" "$npm" "${tag:-none}"
if [ "$cargo" != "$npm" ]; then
    printf '✗ Cargo.toml (%s) and npm/package.json (%s) differ\n  → set both to the same version\n' "$cargo" "$npm" >&2
    exit 1
fi
if [ -n "$tag" ] && [ "$tag" != "v$cargo" ]; then
    printf '✗ tag %s does not match version %s\n  → tag v%s, or bump Cargo.toml and npm/package.json\n' "$tag" "$cargo" "$cargo" >&2
    exit 1
fi
if ! grep -q "^## \[$cargo\]" CHANGELOG.md && [ -n "$tag" ]; then
    printf '✗ CHANGELOG.md has no "## [%s]" section\n  → move the [Unreleased] notes under it\n' "$cargo" >&2
    exit 1
fi
printf '✓ versions agree\n'
