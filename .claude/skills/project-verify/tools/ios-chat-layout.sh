#!/usr/bin/env bash
# The iPhone chat's layout (wheel-y7ms.2): what a transcript folds into and the words on each line, drawn from the
# shared chat library. One finished turn of eleven kinds of tool call, a thought and an edit, then one that edits five
# files, shot under each `chat.tools.summary` (turn, runs, each) and with `chat.edits.shown` 1. Shots in
# `$WHEEL_SHOTS`: `layout-turn.png`, `layout-runs.png`, `layout-each.png`, `layout-shown-1.png`. It installs and
# launches the app with no UI test, so the base commit's build shoots the same fixture for a before-and-after.
#
# Needs WHEEL_IOS_DERIVED_DATA: a simulator build of WheelPhone (build or build-for-testing; project-verify § iPhone
# home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null
status_of() { w space ls | jq -r --arg p "$PA" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
idle() { [ "$(status_of)" = idle ]; }
# ended <text>: the transcript holds the turn's last call and the pane is no longer working (it reads done).
ended() { w agent read "$PA" 2>/dev/null | grep -q -- "$1" && [ "$(status_of)" != working ]; }
check "the agent starts" poll 40 idle
w agent send "$PA" "show tools" >/dev/null
check "the first turn ends" poll 40 ended list_issues
w agent send "$PA" "edit 5 files" >/dev/null
check "the second turn ends" poll 40 ended file-5.go

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$(ls -d "$DD"/Build/Products/*-iphonesimulator/Wheel.app | head -1)"
SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_FORGET_SERVERS=1 \
  SIMCTL_CHILD_WHEEL_START_SPACE=proj SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
check "the phone opens the space" poll 40 plog "home: start space proj"

# shoot <name> [<key> <value>]...: set each setting in the project, let the chat redraw, shoot.
shoot() {
  local name="$1"; shift
  while [ $# -ge 2 ]; do w config set --space "$S" "$1" "$2" >/dev/null; shift 2; done
  sleep 4
  xcrun simctl io "$UDID" screenshot "$SHOTS/layout-$name.png" >/dev/null 2>&1
  check "shot $SHOTS/layout-$name.png" test -s "$SHOTS/layout-$name.png"
}
shoot turn
shoot runs chat.tools.summary runs
shoot each chat.tools.summary each
shoot shown-1 chat.tools.summary turn chat.edits.shown 1
finish
