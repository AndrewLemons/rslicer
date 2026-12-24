#!/bin/bash
# Builds the dependencies and libslic3r into .reference/oracle-build. Safe to run again; finished parts are kept.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(cd "$HERE/../.." && pwd)/.reference/oracle-build
"$HERE/deps.sh"
cmake -S "$HERE" -B "$OUT/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH="$OUT/prefix" \
    -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0 -DCMAKE_IGNORE_PREFIX_PATH="/opt/homebrew;/usr/local" \
    -DCMAKE_EXPORT_COMPILE_COMMANDS=ON >"$OUT/configure.log"
cmake --build "$OUT/build" -j "${JOBS:-8}" --target probe -- ${NINJA_FLAGS:-}
