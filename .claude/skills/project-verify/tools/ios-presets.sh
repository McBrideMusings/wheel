#!/usr/bin/env bash
# § iPhone presets: the machine's Appearance page saves a chat preset, unmarks it when a value
# changes elsewhere, and using it writes the value back. PresetsUITests drives the page.
# Then the Interface size and face reach the phone.
# Shots in `$WHEEL_SHOTS`: `presets-used.png`, `interface-14.png`, `interface-17.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[server]\nname = "presetcheck"\n[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
w config set --machine chat.font.family serif >/dev/null

listed() { [ "$(w preset ls --json | jq -r '[.[] | select(.area=="chat") | .name + (if .current then "*" else "" end)] | join(",")')" = "$1" ]; }
value() { [ "$(w config get "$1")" = "$2" ]; }

ios_ui_start PresetsUITests/testSaveAndUseAChatPreset
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
if step saved; then
  check "saving on the phone reaches the server" poll 10 listed "Reading*"
  w config set --machine chat.font.family mono >/dev/null
  ack saved
fi
if step unmarked; then ack unmarked; fi
if step used; then
  check "using it on the phone writes the face" poll 10 value chat.font.family serif
  xcrun simctl io "$UDID" screenshot "$SHOTS/presets-used.png" >/dev/null 2>&1
  ack used
fi
if step interface; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/interface-14.png" >/dev/null 2>&1
  w config set --machine interface.font.size 17 >/dev/null
  w config set --machine interface.font.family serif >/dev/null
  ack interface
fi
if step interface-large; then
  check "the interface font reaches the phone" poll 10 plog "interface.font: serif 17"
  sleep 1
  xcrun simctl io "$UDID" screenshot "$SHOTS/interface-17.png" >/dev/null 2>&1
  ack interface-large
fi
cp "$SYNC/tree.txt" "$SHOTS/presets-tree.txt" 2>/dev/null
ios_ui_finish presets
