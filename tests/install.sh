#!/bin/sh
# Installer tests: serve a fake release over localhost, run install.sh against
# it in a clean container, and assert on exit codes and installed bytes.
#
#   sh tests/install.sh            run all cases (needs: podman or docker, python3)
set -eu

cd "$(dirname "$0")/.."
ROOT=$(pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# pick a container runtime
if command -v podman >/dev/null 2>&1; then RT=podman
elif command -v docker >/dev/null 2>&1; then RT=docker
else echo "skip: no podman/docker"; exit 0
fi
IMAGE=${ZORVIK_TEST_IMAGE:-docker.io/library/alpine:latest}

# fake release: a tarball with a `zorvik` script inside, plus its sha256
mkdir -p "$WORK/serve"
printf '#!/bin/sh\necho zorvik-fake 0.0.0-test\n' > "$WORK/zorvik"
chmod +x "$WORK/zorvik"
tar czf "$WORK/serve/zorvik-x86_64-linux.tar.gz" -C "$WORK" zorvik
( cd "$WORK/serve" && sha256sum zorvik-x86_64-linux.tar.gz > zorvik-x86_64-linux.tar.gz.sha256 )

# serve on a free-ish port
PORT=8731
python3 -m http.server "$PORT" --directory "$WORK/serve" >/dev/null 2>&1 &
SRV=$!
trap 'kill $SRV 2>/dev/null || true; rm -rf "$WORK"' EXIT
sleep 1

fail=0
check() { # check <name> <expected-exit> <script>
    name=$1; want=$2; script=$3
    out=$($RT run --rm -v "$ROOT":/src:ro -v "$WORK":/work,z \
        -e ZORVIK_RELEASE_URL="http://host.containers.internal:$PORT" \
        "$IMAGE" sh -c "$script" 2>&1) && got=0 || got=$?
    if [ "$got" = "$want" ]; then
        echo "ok   $name"
    else
        echo "FAIL $name (exit $got, wanted $want)"
        echo "$out" | sed 's/^/     /'
        fail=1
    fi
}

BASE="ZORVIK_RELEASE_URL=http://host.containers.internal:$PORT \
      ZORVIK_INSTALL_DIR=/work/bin sh /src/install.sh"

# clean images may lack curl/wget/tar; install what the docs tell users to install
PREP="command -v curl >/dev/null || command -v wget >/dev/null || \
  { apt-get update -qq && apt-get install -y -qq curl; } >/dev/null 2>&1 || \
  dnf install -y -q curl >/dev/null 2>&1 || pacman -Sy --noconfirm curl >/dev/null 2>&1 || \
  apk add -q curl >/dev/null 2>&1; \
  command -v tar >/dev/null || dnf install -y -q tar >/dev/null 2>&1;"

# 0. no downloader: clear message, not a crash
check "no curl/wget says what to install" 2 "PATH=/nonexistent:/bin; command -v curl >/dev/null && exit 2; $BASE"

# 1. happy path
check "installs and verifies checksum" 0 "$PREP $BASE && /work/bin/zorvik"

# 2. tampered archive: corrupt a byte, checksum must reject it
mkdir -p "$WORK/bad"
cp "$WORK/serve/zorvik-x86_64-linux.tar.gz" "$WORK/bad/x.tar.gz"
printf 'X' | dd of="$WORK/bad/x.tar.gz" bs=1 seek=100 conv=notrunc status=none
cp "$WORK/serve/zorvik-x86_64-linux.tar.gz.sha256" "$WORK/bad/zorvik-x86_64-linux.tar.gz.sha256"
python3 -m http.server 8732 --directory "$WORK/bad" >/dev/null 2>&1 &
SRV2=$!
trap 'kill $SRV $SRV2 2>/dev/null || true; rm -rf "$WORK"' EXIT
sleep 1
out=$($RT run --rm -v "$ROOT":/src:ro -v "$WORK":/work,z \
    "$IMAGE" sh -c 'ZORVIK_RELEASE_URL="http://host.containers.internal:8732" \
        ZORVIK_INSTALL_DIR=/work/bin2 sh /src/install.sh' 2>&1) && got=0 || got=$?
if [ "$got" != 0 ] && ! [ -e "$WORK/bin2/zorvik" ]; then
    echo "ok   rejects tampered archive"
else
    echo "FAIL rejects tampered archive (exit $got)"; echo "$out" | sed 's/^/     /'; fail=1
fi

# 3. unreachable server
$RT run --rm -v "$ROOT":/src:ro "$IMAGE" sh -c \
    'ZORVIK_RELEASE_URL="http://host.containers.internal:1" ZORVIK_INSTALL_DIR=/work/bin3 sh /src/install.sh' \
    >/dev/null 2>&1 && got=0 || got=$?
if [ "$got" != 0 ]; then echo "ok   fails loudly when server unreachable"; else
    echo "FAIL fails loudly when server unreachable"; fail=1; fi

exit $fail