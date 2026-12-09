#!/usr/bin/env bash
# wheel-zpa4.1.4: each client keeps its own view (ADR-0021), the daemon's half. wheeld holds no
# active space and no focused pane, and a CLI command with no space takes the calling pane's space,
# or fails naming --space. The GPUI app reporting each window's view to `wheel client ls`, and a
# switch in one window moving no other, are clients/gpui/src/bin/check.rs `reported` and
# `window_commands`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
trap cleanup EXIT

start_daemon --state-file "$SCR/spaces.json"
mkspaces() {
  local i d
  for i in $(seq 1 "$1"); do d="$SCR/proj$i"; mkdir -p "$d"; w space new --dir "$d"; done
}
IDS=($(mkspaces 2))
A=${IDS[0]} B=${IDS[1]}
pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
PB="$(pane_of "$B")"

check "the listing carries no active space" test "$(w space ls | jq 'has("active")')" = false
check "a space carries no focus" test "$(w space ls | jq '.spaces[0] | has("focus")')" = false

# A CLI command with no space takes the calling pane's space; outside a pane it fails naming --space.
D="$SCR/artifacts-here"; mkdir -p "$D"
OUT="$(env -u WHEEL_SPACE WHEEL_PANE="$PB" "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$INST/token" artifact new x 2>&1)"
check "artifact new from B's pane lands in B's directory" bash -c "[[ '$OUT' == $(w space ls | jq -r --arg s "$B" '.spaces[] | select(.id==$s) | .cwd')/* ]]"
ERR="$(env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$INST/token" artifact new y 2>&1)"; RC=$?
check "artifact new outside a pane fails" test "$RC" -ne 0
check "...naming --space" bash -c "[[ '$ERR' == *--space* ]]"

finish
