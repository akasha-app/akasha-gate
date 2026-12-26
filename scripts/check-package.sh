#!/usr/bin/env bash
# Starts the binary of a packed archive, so a release never carries one that
# was not started once.
set -euo pipefail
archive=${1:?expected an archive built for this machine}
tag=${2:?expected the vX.Y.Z tag it was built for}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$archive" -C "$work"
cd "$work/$(basename "$archive" .tar.gz)"
export AKASHA_DIR="$work/akasha"
test "$(./akasha-gate --version)" = "akasha-gate ${tag#v}"
./akasha-gate install skills "$work/skills-check"
cmp skills/akasha-gate/SKILL.md "$work/skills-check/akasha-gate/SKILL.md"
