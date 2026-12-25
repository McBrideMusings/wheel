#!/usr/bin/env bash
# § iPhone chat blocks: a reply with the five GitHub alerts, task boxes, a lettered option and a
# picture path. ChatMarksUITests taps the box and the option; phone.log holds what the composer
# then reads. Shots in `$WHEEL_SHOTS`: `marks-filled.png`, `marks-unticked.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
cp "$(find "$REPO/apple" -name '*.png' -size +1k -size -300k | head -1)" "$SCR/proj/pic.png"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null

ios_ui_start ChatMarksUITests/testABoxAndAnOptionFillTheComposer
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
w agent send "$PA" "> [!NOTE]
> A note.

> [!TIP]
> A tip.

> [!IMPORTANT]
> Restart **now**.

> [!WARNING]
> A warning.

> [!CAUTION]
> A caution.

- [ ] Ship it
- [x] Built it

**7A. Keep it**

\`$SCR/proj/pic.png\`" >/dev/null
if step filled; then
  check "the composer holds the box's line and the option's key" poll 10 plog "composer mark in .*: \[x\] Ship it | 7A"
  sleep 2
  xcrun simctl io "$UDID" screenshot "$SHOTS/marks-filled.png" >/dev/null 2>&1
  ack filled
fi
if step unticked; then
  check "a second tap takes the box's line out" poll 10 plog "composer mark in .*: 7A$"
  xcrun simctl io "$UDID" screenshot "$SHOTS/marks-unticked.png" >/dev/null 2>&1
  ack unticked
fi
cp "$SYNC/tree.txt" "$SHOTS/marks-tree.txt" 2>/dev/null
ios_ui_finish marks
finish
