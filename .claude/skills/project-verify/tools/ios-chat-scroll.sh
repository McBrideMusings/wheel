#!/usr/bin/env bash
# Records the iPhone transcript while ChatScrollUITests flicks it: `$WHEEL_SHOTS/scroll.mp4`.
# Needs WHEEL_IOS_DERIVED_DATA (a build-for-testing of WheelPhone) and WHEEL_REPLAY (a `--replay` dump).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s --replay %s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$WHEEL_REPLAY" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
status_of() { w space ls | jq -r --arg p "$PA" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
ready() { [ "$(status_of)" != working ]; }
check "the agent starts" poll 40 ready
for i in $(seq 1 14); do
  w agent send "$PA" "question $i" >/dev/null
  sleep 2
  check "turn $i ends" poll 40 ready
done

ios_ui_start ChatScrollUITests/testFlickTranscript
step ready
xcrun simctl io "$UDID" recordVideo --codec h264 --force "$SHOTS/scroll.mp4" >"$SCR/record.log" 2>&1 &
REC=$!
sleep 1
ack ready
step done
kill -INT "$REC"; wait "$REC"
ack done
ios_ui_finish scroll
finish
