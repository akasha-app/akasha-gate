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
# It has to get as far as looking for a Gate that runs.
[[ $(./akasha-gate status) == *'"not_running"'* ]]
