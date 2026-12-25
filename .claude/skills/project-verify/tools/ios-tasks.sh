#!/usr/bin/env bash
# § iPhone background tasks sheet (wheel-grl9.2.10): an agent running a command and two subagents
# (`wheel-fake-agent`'s "start background"). TasksUITests, with real taps, checks the command's row and the
# subagents' line above the composer, opens the sheet from each, checks the command's stop button and live timer, stops it (wheeld sends Claude Code's `stop_task`),
# then this script ends the tasks ("end background": the command failed with exit code 2, the subagents
# completed) and the test checks the Finished rows and the command's detail, then the subagents' line, still above the composer. Shots in `$WHEEL_SHOTS`:
# `tasks-rows.png`, `tasks-running.png`, `tasks-stopped.png`, `tasks-failed.png`, `tasks-detail.png`, `tasks-finished.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home). With
# SHOTS_ONLY=1 it installs that build's app, opens nothing and shoots the chat, so the base commit's build
# shoots the same fixture. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w agent send "$PA" "start background" >/dev/null
w agent wait "$PA" --timeout 20 >/dev/null
w pane focus "$PA" >/dev/null

if [ -n "${SHOTS_ONLY:-}" ]; then
  UDID="$("$SIM" acquire)"
  xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
  xcrun simctl install "$UDID" "$(ls -d "$DD"/Build/Products/*-iphonesimulator/Wheel.app | head -1)"
  SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
  check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
  sleep 6
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-chat.png" >/dev/null 2>&1
  echo "shot $SHOTS/tasks-chat.png"
  finish
  exit
fi

ios_ui_start TasksUITests/testStopAndFinished
if step rows; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-rows.png" >/dev/null 2>&1
  ack rows
fi
if step running; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-running.png" >/dev/null 2>&1
  ack running
fi
if step stopped; then
  check "phone.log records the stop taken" plog "task stop bash-1: taken"
  check "wheeld asked the agent to stop the task" grep -q "stopping background task" "$(LOG)"
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-stopped.png" >/dev/null 2>&1
  w agent send "$PA" "end background" >/dev/null
  ack stopped
fi
if step failed; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-failed.png" >/dev/null 2>&1
  ack failed
fi
if step detail; then
  sleep 1
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-detail.png" >/dev/null 2>&1
  ack detail
fi
if step finished; then
  sleep 1
  xcrun simctl io "$UDID" screenshot "$SHOTS/tasks-finished.png" >/dev/null 2>&1
  ack finished
fi
ios_ui_finish tasks
finish
