#!/bin/bash
# Compiles a C++ snippet against the reference libslic3r and runs it: run.sh <file.cpp> [args]
# Set OUT=<path> to only build, leaving the binary there.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
BUILD=$ROOT/.reference/oracle-build/build
[ -x "$BUILD/probe" ] || { echo "run tools/oracle/build.sh first" >&2; exit 1; }
SOURCE=$(cd "$(dirname "$1")" && pwd)/$(basename "$1"); shift

# Rebuild only when the snippet or the helpers changed.
KEY=$(cat "$SOURCE" "$HERE/oracle.hpp" | shasum | cut -c1-16)
BIN=$BUILD/snippets/$(basename "$SOURCE" .cpp)-$KEY
if [ ! -x "$BIN" ]; then
    mkdir -p "$BUILD/snippets"
    COMPILE=$(ninja -C "$BUILD" -t commands probe | grep -- '-c .*/tools/oracle/probe.cpp' | sed -E 's/ -MD .*//; s/-O3/-O1/')
    LINK=$(ninja -C "$BUILD" -t commands probe | tail -1 | sed -E 's/^: && //; s/ && :$//')
    LINK=${LINK/CMakeFiles\/probe.dir\/probe.cpp.o/$BIN.o}
    cd "$BUILD"
    eval "$COMPILE -I'$HERE' -DORCA_RESOURCES='\"$ROOT/.reference/orca-v2.5.4/resources\"' -o '$BIN.o' -c '$SOURCE'"
    eval "${LINK/-o probe /-o '$BIN' }" 2> >(grep -v 'ignoring duplicate libraries' >&2)
    rm "$BIN.o"
    cd - >/dev/null
fi
if [ -n "${OUT:-}" ]; then cp "$BIN" "$OUT"; else exec "$BIN" "$@"; fi
