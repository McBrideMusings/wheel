#!/usr/bin/env bash
# § iOS composer paste: a picture on the pasteboard goes into the composer's tray by the edit menu's Paste and by ⌘V
# (PasteUITests, real taps), plain text still pastes as text, and the agent gets all three uploaded paths.
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null

# ⌘V straight after the menu's Paste, in a launch of its own; `first responder:` lines in its phone.log.
ios_ui_start PasteUITests/testCommandVStraightAfterMenuPaste
if step straight; then ack straight; fi
ios_ui_finish paste-straight
# The next launch's pictures are counted from none, and it has its own app container.
rm -f "$INST/uploads/$P"/*Pasted-* "$SYNC"/*
PLOG=""

ios_ui_start PasteUITests/testPastedPicturesAttach
if step pasted; then
  check "three pasted pictures are stored on the Mac" poll 30 bash -c "[ \"\$(ls '$INST/uploads/$P' | grep -c 'Pasted-.*png')\" = 3 ]"
  sleep 2
  xcrun simctl io "$UDID" screenshot "$SHOTS/paste-chips.png" >/dev/null 2>&1
  ack pasted
fi
if step sent; then
  sent() { [ "$($WHEEL --url "ws://127.0.0.1:$PORT/ws" --token-file "$INST/token" agent read "$P" | grep -o "uploads/$P/[A-Za-z0-9._-]*Pasted-[A-Za-z0-9._-]*png" | sort -u | grep -c .)" = 3 ]; }
  check "the agent receives the three pictures' paths" poll 20 sent
  sleep 3
  xcrun simctl io "$UDID" screenshot "$SHOTS/paste-sent.png" >/dev/null 2>&1
  ack sent
fi
ios_ui_finish paste
finish
