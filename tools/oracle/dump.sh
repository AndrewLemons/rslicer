#!/bin/bash
# Writes the reference's intermediate stages for a parity case to .reference/cases/<case>/stages: dump.sh <case>
# Settings come from the cached reference G-code, models and their placement from a project the reference exports.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../.."
CASE=$PWD/.reference/cases/$1
cargo --quiet parity reference "$1" >/dev/null
PROJECT=$(cargo --quiet parity project "$1")
rm -rf "$CASE/stages"
"$HERE/run.sh" "$HERE/stages.cpp" "$CASE/reference/plate_1.gcode" "$CASE/stages" "$PROJECT" >/dev/null
rm -rf "$CASE/stages/orcaslicer_model"
echo "$CASE/stages"
ls "$CASE/stages"
