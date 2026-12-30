#!/usr/bin/env bash
# § iPhone card items (wheel-0but.7): a card an agent puts in its transcript (`wheel agent card`) draws live on the
# phone. Agent A's chat is the phone's page; agent B beside it replies, then waits on a request. A pane card for B in
# A's transcript is one line with B's kind, name, space and latest reply; B's request card shows above A's composer; an
# artifact card is a link (its page opens in a sheet on a tap, which this check does not make). The phone logs each card
# it draws to phone.log, and `simctl io screenshot` saves the screen (WHEEL_SHOTS=<dir>, `card-phone.png`).
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool simulator.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() { [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
PB="$(w pane split "$PA" right)"
w pane start "$PB" agent >/dev/null
w pane rename "$PB" "Deploy watcher" >/dev/null
( cd "$SCR/proj" && w artifact new build-status --space "$S" >/dev/null )
DIR="$(w artifact ls --json --space "$S" | jq -r '.[] | select(.name=="build-status") | .path // empty')"
[ -n "$DIR" ] || DIR="$SCR/proj/.wheel/artifacts/build-status"
printf '<!doctype html><meta name="viewport" content="width=device-width"><link rel="stylesheet" href=".wheel/wheel.css"><h2>Build status</h2><p>12 of 14 checks passed.</p>\n' >"$DIR/index.html"
w pane focus "$PA" >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
PLOG="$DATA/Documents/phone.log"
rm -f "$PLOG"
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }

code="$(w remote pair --address 127.0.0.1)"
SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off SIMCTL_CHILD_WHEEL_START_SPACE=proj xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"

w agent send "$PA" "show me the deploy" >/dev/null
w agent wait "$PA" --timeout 20 >/dev/null
w agent send "$PB" "watching the deploy" >/dev/null
w agent wait "$PB" --timeout 20 >/dev/null
bg w agent send "$PB" "permission described"
check "B's request is waiting" poll 20 bash -c "[ -n \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file $INST/token perm list | jq -r '.[0].id // empty')\" ]"
ID="$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file "$INST/token" perm list | jq -r '.[0].id // empty')"
check "a pane card goes into A's transcript" w agent card --agent "$PA" --pane "$PB"
check "an artifact card goes into A's transcript" w agent card --agent "$PA" --artifact build-status
check "the phone draws the pane card with B's request" poll 30 plog "card in .*: pane $PB (agent, Deploy watcher, .*) request $ID reply"
check "B's request strip shows above A's composer" poll 5 plog "permission strip $ID:"
check "the pane card shows B's latest reply" poll 5 plog "card in .*: pane $PB .* reply echo: watching the deploy"
check "the phone draws the artifact card as a link" poll 10 plog "card in .*: artifact build-status link page k"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/card-phone.png" >/dev/null 2>&1
echo "     shot $SHOTS/card-phone.png"

# Only lines logged after the answer count: the card drew "request none" before the request arrived too.
SEEN="$(wc -l <"$PLOG")"
[ -n "$ID" ] && w perm answer "$ID" allow >/dev/null
since() { tail -n +"$((SEEN + 1))" "$PLOG" | grep -q -- "$1"; }
check "the pane card drops the request once it is answered" poll 20 since "card in .*: pane $PB (agent, Deploy watcher, .*) request none"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/card-phone-answered.png" >/dev/null 2>&1
echo "     shot $SHOTS/card-phone-answered.png"
w agent wait "$PB" --timeout 20 >/dev/null
bg w agent send "$PB" "question"
check "B's question is waiting" poll 20 bash -c "[ -n \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file $INST/token perm list | jq -r '.[0].id // empty')\" ]"
QID="$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file "$INST/token" perm list | jq -r '.[0].id // empty')"
check "B's question card shows above A's composer" poll 10 plog "permission card $QID:"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/card-phone-question.png" >/dev/null 2>&1
echo "     shot $SHOTS/card-phone-question.png"
[ "$FAIL" -eq 0 ] || { echo "--- phone.log"; grep -i "card\|web pane" "$PLOG" | tail -30; }
finish
