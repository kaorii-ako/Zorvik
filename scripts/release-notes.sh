#!/bin/sh
# Prints the CHANGELOG.md section for version $1 (without the heading).
set -eu
awk -v v="$1" '
    /^## \[/ { if (on) exit; if (index($0, "## [" v "]") == 1) { on = 1; next } }
    on { print }
' CHANGELOG.md
