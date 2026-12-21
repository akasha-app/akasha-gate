#!/usr/bin/env bash
set -euo pipefail
umask 022
tag=${1:?expected a vX.Y.Z tag}
[[ $tag == v* ]] || { echo "Expected a v-prefixed tag" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -R Cargo.toml Cargo.lock src skills "$work/"
perl scripts/stamp-version.pl "${tag#v}" "$work"

target=$(rustc -vV | awk '/^host:/ {print $2}')
name=akasha-gate-$tag-$target
cargo build --release --locked --bin akasha-gate \
  --manifest-path "$work/Cargo.toml" --target-dir "$PWD/target"
dir=$work/$name
mkdir -p "$dir" dist
cp target/release/akasha-gate LICENSE README.md "$dir/"
cp -R skills docs "$dir/"
archive=dist/$name.tar.gz
COPYFILE_DISABLE=1 tar -czf "$archive" -C "$work" "$name"

mkdir "$work/check"
tar -xzf "$archive" -C "$work/check"
cd "$work/check/$name"
export AKASHA_DIR="$work/akasha"
test "$(./akasha-gate --version)" = "akasha-gate ${tag#v}"
./akasha-gate install skills "$work/skills-check"
cmp skills/akasha-gate/SKILL.md "$work/skills-check/akasha-gate/SKILL.md"
