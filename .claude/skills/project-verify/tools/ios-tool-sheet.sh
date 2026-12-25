#!/usr/bin/env bash
# § iPhone tool-call sheet (wheel-grl9.2.11): an agent running three Bash calls (`wheel-fake-agent`'s "tool
# sheet": a described one that printed three lines, one that failed with exit code 2, one still running).
# ToolSheetUITests, with real taps, opens each call's sheet from its line and checks the badge, the exit code,
# the folder, "Running…" on the live call, the copy buttons, and Rerun, after which this script checks that a
# new terminal pane ran the command in the agent's folder. Shots in `$WHEEL_SHOTS`: `tool-running.png`,
# `tool-failed.png`, `tool-succeeded.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home). With
# SHOTS_ONLY=1 it installs that build's app, opens nothing and shoots the chat as it stands, so the base
# commit's build shoots the same fixture. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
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

if [ -n "${SHOTS_ONLY:-}" ]; then
  UDID="$("$SIM" acquire)"
  xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
  xcrun simctl install "$UDID" "$(ls -d "$DD"/Build/Products/*-iphonesimulator/Wheel.app | head -1)"
  SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
  check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
  sleep 6
  xcrun simctl io "$UDID" screenshot "$SHOTS/tool-chat.png" >/dev/null 2>&1
  echo "shot $SHOTS/tool-chat.png"
  finish
  exit
fi

ios_ui_start ToolSheetUITests/testRunningSucceededFailedAndRerun "WHEEL_TOOL_FOLDER=/proj"
# Sent once the phone is connected, so the last call is still running when the test opens it; the turn
# stays busy for 30 minutes, so this does not wait for it.
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
w agent send "$PA" "tool sheet" >/dev/null
if step running; then
  check "phone.log records the sheet opening on the live call" plog "tool sheet opened: call sheet-live"
  xcrun simctl io "$UDID" screenshot "$SHOTS/tool-running.png" >/dev/null 2>&1
  ack running
fi
if step failed; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/tool-failed.png" >/dev/null 2>&1
  ack failed
fi
if step succeeded; then
  check "phone.log records copying the output (16 bytes)" plog "tool sheet copy: Output 16 bytes"
  check "phone.log records copying the command" plog "tool sheet copy: Command"
  xcrun simctl io "$UDID" screenshot "$SHOTS/tool-succeeded.png" >/dev/null 2>&1
  ack succeeded
fi
if step rerun; then
  check "phone.log records the rerun in the folder" plog "tool sheet rerun: call sheet-ok"
  new_pane() { w space ls | jq -r --arg s "$S" --arg a "$PA" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane") | .id | select(. != $a)][0] // empty'; }
  has_new_pane() { [ -n "$(new_pane)" ]; }
  check "a second pane opened beside the agent" poll 20 has_new_pane
  TP="$(new_pane)"
  screen_has() { w term read "$TP" | grep -qE "$1"; }
  check "the terminal ran the command: gamma on its own line" poll 20 screen_has '^gamma'
  check "the command ran after a cd into the agent's folder" poll 10 screen_has "cd '[^']*/proj' && "
  ack rerun
fi
cp "$SYNC/tree.txt" "$SHOTS/tool-tree.txt" 2>/dev/null
ios_ui_finish tool
finish
