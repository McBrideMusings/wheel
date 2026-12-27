#!/usr/bin/env bash
# iPhone home (wheel-grl9.2.2, HANDOFF.md R1): the app opens on every session of the server and their spaces, a row's
# ••• while an agent works and orange dot while one waits, the eye's dots (orange waiting, green finished unseen), ⌄ collapse, search, a row opening its space
# under that page's own header, back returning home and the eye's agents with Allow. Driven with real taps by
# WheelPhoneUITests/HomeUITests against this script's own wheeld; the test writes `$SYNC/step-<name>` at each step and
# waits for `$SYNC/ack-<name>`. Shots go to $WHEEL_SHOTS (default $SCR/shots).
#
# The fixture: session Main holds wheel (two agents working, two idle), alpha (two agents that will wait on a
# permission, one idle) and beta (one waiting, one idle); session Mobile holds app; session Games holds chess.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (project-verify § iPhone
# home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

first_pane() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
for d in wheel alpha beta app chess; do mkdir -p "$SCR/$d"; done
W="$(w space new --dir "$SCR/wheel")"
SESSION="$(w session ls --json | jq -r '.[0].id')"
w session rename "$SESSION" Main >/dev/null
A="$(w space new --dir "$SCR/alpha" --session Main)"
B="$(w space new --dir "$SCR/beta" --session Main)"
w session new Mobile >/dev/null
w space new --dir "$SCR/app" --session Mobile >/dev/null
w session new Games >/dev/null
C="$(w space new --dir "$SCR/chess" --session Games)"

WP1="$(first_pane "$W")"; WP2="$(w pane split "$WP1" right)"; WP3="$(w pane split "$WP2" right)"; WP4="$(w pane split "$WP3" right)"
AP1="$(first_pane "$A")"; AP2="$(w pane split "$AP1" right)"; AP3="$(w pane split "$AP2" right)"
BP1="$(first_pane "$B")"; BP2="$(w pane split "$BP1" right)"
CP1="$(first_pane "$C")"
for p in $WP1 $WP2 $WP3 $WP4 $AP1 $AP2 $AP3 $BP1 $BP2 $CP1; do w pane start "$p" agent >/dev/null; done
# The first has replied before it works, so its card in the agents view shows that last message.
w agent send "$WP1" "hello" >/dev/null
bg w agent send "$WP1" "work slowly 600"
bg w agent send "$WP2" "work slowly 600"
count_status() { w space ls | jq --arg k "$1" '[.spaces[].root | .. | select(.status?.kind == $k)] | length'; }
for _ in $(seq 1 60); do [ "$(count_status working)" = 2 ] && break; sleep 0.5; done
eq "two agents are working" "$(count_status working)" 2
eq "no agent waits yet" "$(count_status needs_you)" 0

ios_ui_start HomeUITests/testHome

if step quiet; then
  ok "home listed Main, Mobile and Games with Main's spaces in order, wheel working and no dot on the eye (the UI test asserts each)"
  check "phone.log names home's sessions" plog "home: shown, .*\[Main:3,Mobile:1,Games:1\]"
  # chess sits in Games, a session the phone is not showing: the eye lists it all the same.
  for p in $AP1 $AP2 $BP1 $CP1; do bg w agent send "$p" "permission described"; done
  bg w agent send "$WP3" "hello"
  for _ in $(seq 1 60); do [ "$(count_status needs_you)" = 4 ] && break; sleep 0.5; done
  eq "four agents wait on a permission, one in Games" "$(count_status needs_you)" 4
  ack quiet
fi
if step waiting; then
  ok "alpha's row and the eye carry the orange dot, the eye a green one too (the UI test asserts them)"
  ack waiting
fi
if step opened; then
  eq "a tap on alpha's row took the phone to alpha in Main" \
    "$(w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | "\(.session) \(.space)"')" "$SESSION $A"
  check "phone.log has the row's tap" plog "home: open $A"
  check "phone.log has home giving way" plog "home: left for space $A"
  ack opened
fi
if step made; then
  made="$(w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .space')"
  check "+ took the phone to a space that is not one of the fixture's" test -n "$made" -a "$made" != "$W" -a "$made" != "$A" -a "$made" != "$B" -a "$made" != "$C"
  check "phone.log has home giving way to the new space" plog "home: left for new space"
  ack made
fi
if step made-session; then
  eq "New Session took the phone to the Fresh session" \
    "$(w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .session')" \
    "$(w session ls --json | jq -r '.[] | select(.name=="Fresh") | .id')"
  check "phone.log has home giving way to the new session" plog "home: left for new session"
  ack made-session
fi
if step allowed; then
  check "phone.log has back to home" plog "page header: back to home"
  check "the eye listed every session's agents, chess's in Games included" plog "home agents: .*chess"
  for _ in $(seq 1 40); do [ "$(count_status needs_you)" = 3 ] && break; sleep 0.25; done
  eq "Allow on the agents sheet answered one request: three agents still wait" "$(count_status needs_you)" 3
  ack allowed
fi

ios_ui_finish home
finish
