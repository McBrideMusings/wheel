#!/usr/bin/env bash
# § iPhone link menu: an agent echoes a web link and a file link. LinkMenuUITests long-presses each and
# checks the link's own menu opens, and that a press beside them opens the message menu. Shots in
# `$WHEEL_SHOTS`: `link-web.png`, `link-file.png`, `link-message.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
echo notes >"$SCR/proj/notes.md"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null

ios_ui_start LinkMenuUITests/testLongPressOnALinkOpensItsMenu
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
w agent send "$PA" $'read https://example.com/page and notes.md today\n\n- item https://example.com/in-list\n\n| where |\n|---|\n| https://example.com/in-table |\n\nlong https://example.com/a/very/long/path/that/has/to/wrap/onto/a/second/line/of/the/phone' >/dev/null
if step web; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/link-web.png" >/dev/null 2>&1
  ack web
fi
if step file; then
  check "phone.log records copying the link" plog "link menu copy-link https://example.com/page"
  xcrun simctl io "$UDID" screenshot "$SHOTS/link-file.png" >/dev/null 2>&1
  ack file
fi
if step message; then
  check "phone.log records copying the relative path" plog "link menu copy-relative .*/proj/notes.md"
  xcrun simctl io "$UDID" screenshot "$SHOTS/link-message.png" >/dev/null 2>&1
  ack message
fi
if step tap; then
  check "phone.log records the tap following the link" poll 20 plog "link tapped https://example.com/page"
  ack tap
fi
cp "$SYNC/tree.txt" "$SHOTS/link-tree.txt" 2>/dev/null
ios_ui_finish link
finish
