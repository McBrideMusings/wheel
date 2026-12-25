#!/usr/bin/env bash
# Phone session overview: the header button, one rect per pane, a swipe between the session's spaces, a tap that shows a
# pane there, X keeping the chat's scroll position, and the button on a terminal page. Driven with real taps by
# WheelPhoneUITests/OverviewUITests against this script's own wheeld.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

first_pane() { w space ls | jq -r --arg s "$1" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id'; }
mkdir -p "$SCR/wheel" "$SCR/turnstile"
S1="$(w space new --dir "$SCR/wheel")"; P1="$(first_pane "$S1")"
P2="$(w pane split "$P1" right)"
w pane start "$P1" agent >/dev/null
w pane start "$P2" terminal >/dev/null
S2="$(w space new --dir "$SCR/turnstile")"; P3="$(first_pane "$S2")"
w pane start "$P3" terminal >/dev/null
for i in 1 2 3 4 5 6 7 8; do w agent send "$P1" "turn $i of a conversation long enough to scroll back through" >/dev/null 2>&1; sleep 1; done
w pane focus "$P1" >/dev/null

# A second wheeld whose focused pane has the id the phone is on when it switches servers.
INST2="$SCR/inst2"; mkdir -p "$INST2" "$SCR/second"
PORT2="$(pick_port)"; RPORT2="$(PORT=$((PORT2 + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[server]\nname = "second"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT2" >"$INST2/wheel.toml"
SHELL=/bin/sh bg "$WHEELD" --usage-fixture "$NO_USAGE" --listen "127.0.0.1:$PORT2" --support-dir "$INST2" --machine-file "$INST2/wheel.toml" --log-dir "$SCR/logs2" --cli "$WHEEL" --state-file "$SCR/spaces2.json"
poll 15 test -s "$INST2/token"
w2() { "$WHEEL" --url "ws://127.0.0.1:$PORT2/ws" --token-file "$INST2/token" "$@"; }
poll 15 w2 space ls
S3="$(w2 space new --dir "$SCR/second")"
Q="$(w2 space ls | jq -r --arg s "$S3" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
EXTRA=()
for _ in $(seq 1 20); do [ "$Q" = "$P3" ] && break; EXTRA+=("$Q"); Q="$(w2 pane split "$Q" right)"; done
eq "the second wheeld has a pane with the same id" "$Q" "$P3"
for p in "${EXTRA[@]}"; do w2 pane close "$p" >/dev/null; done
w2 pane start "$Q" terminal >/dev/null

phone_pane() { w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .pane // "none"'; }

PAIRS="[$(w remote pair --address 127.0.0.1),$(w2 remote pair --address 127.0.0.1)]"
ios_ui_start OverviewUITests/testOverview "WHEEL_PAIR_JSON=$PAIRS" "WHEEL_AGENT_PANE=$P1" "WHEEL_TERM_PANE=$P2" "WHEEL_OTHER_PANE=$P3"

if step previewing; then
  w term send "$P2" 'printf "\033[6n"; if IFS= read -rs -t 3 -d R r; then echo "query-$((1+1))-answered"; else echo "query-$((1+1))-unanswered"; fi' --enter
  check "the terminal preview answers no query" w term read "$P2" --until "query-2-unanswered" --timeout 15
  ack previewing
fi
if step other-space; then
  for _ in $(seq 1 40); do [ "$(phone_pane)" = "$P3" ] && break; sleep 0.25; done
  eq "the phone shows the tapped pane" "$(phone_pane)" "$P3"
  check "phone.log has the overview's open" plog "overview open: session"
  check "phone.log has the tap" plog "overview tap $P3 in $S2"
  check "the terminal rect streamed" plog "overview embed terminal overview:$P2"
  ack other-space
fi
if step pinned; then
  check "Pin on another space's pane pins it in that space" poll 10 plog "pin $P1 in $S1:"
  ack pinned
fi
second_attached() { plog . && sed -n '/showing server second/,$p' "$PLOG" | grep -q "attached to"; }
if step done; then
  check "the second server's terminal page attached" poll 15 second_attached
  ack done
fi
ios_ui_finish overview
finish
