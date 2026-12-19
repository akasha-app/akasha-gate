#!/bin/bash
# Gate with the real keychain of macOS. It writes to the login keychain, so it
# belongs in a virtual machine and refuses to run elsewhere unless told to:
#
#   KEYCHAIN_PASSWORD=<login password> tests/keychain.sh target/debug/akasha-gate
set -euo pipefail

gate=$1
if [[ $(sysctl -n kern.hv_vmm_present) != 1 ]]; then
  echo "this is no virtual machine; it would write to your own keychain" >&2
  exit 1
fi
security unlock-keychain -p "$KEYCHAIN_PASSWORD" ~/Library/Keychains/login.keychain-db

AKASHA_GATE_DIR=$(cd "$(mktemp -d /tmp/gate.XXXX)" && pwd -P)/gate
export AKASHA_GATE_DIR
item=(-s akasha-gate -a "$AKASHA_GATE_DIR/vault")
pid=

fail() {
  echo "FAILED: $1" >&2
  exit 1
}

start() {
  "$gate" serve >"$AKASHA_GATE_DIR.log" 2>&1 &
  pid=$!
  for _ in $(seq 100); do
    "$gate" status >/dev/null && return
    sleep 0.1
  done
  cat "$AKASHA_GATE_DIR.log"
  fail "$1"
}

stop() {
  kill "$pid"
  wait "$pid" || true
}

start "the first start makes a key"
security find-generic-password "${item[@]}" >/dev/null || fail "the key is in the keychain"
stop
start "the second start finds the key"
grep -rqs "AGE-SECRET-KEY" "$AKASHA_GATE_DIR" && fail "no file holds the key"
[[ $("$gate" --as akasha open-run --task 12) == *'"socket"'* ]] || fail "a run opens"
stop

[[ $(AKASHA_GATE_KEY=$("$gate" key) "$gate" serve) == *master_key* ]] ||
  fail "a key in the environment is refused"
security delete-generic-password "${item[@]}" >/dev/null
[[ $("$gate" serve) == *master_key* ]] || fail "a vault without its key is not given a new one"
security find-generic-password "${item[@]}" 2>/dev/null && fail "nothing was written in its place"
echo "the keychain works"
