#!/usr/bin/env bash
# Import into a fresh disposable keychain owned by the signing step.
set -euo pipefail
umask 077
keychain=${1:?expected a new temporary keychain path}
[[ ! -e $keychain && ! -L $keychain ]]
: "${MACOS_SIGNING_P12:?Missing signing certificate}" "${MACOS_SIGNING_PASSWORD:?Missing signing password}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
password=$(openssl rand -hex 32)
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
printf '%s' "$MACOS_SIGNING_P12" | base64 -D > "$work/identity.p12"
security import "$work/identity.p12" -k "$keychain" -P "$MACOS_SIGNING_PASSWORD" -x -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
security find-identity -p codesigning "$keychain" | awk '/^[[:space:]]*1\)/ {print $2}'
