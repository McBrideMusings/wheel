#!/usr/bin/env bash
# Swipes over a terminal pane's page on the phone: sideways changes pane unless the program captures
# the mouse, up and down stays the terminal's. Drives WheelPhoneUITests/TerminalSwipeUITests.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator.
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/wheel"
S="$(w space new --dir "$SCR/wheel")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
P3="$(w pane split "$P2" right)"
w pane start "$P1" agent >/dev/null
w pane start "$P2" terminal >/dev/null
w pane start "$P3" agent >/dev/null
w pane focus "$P1" >/dev/null

ios_ui_start TerminalSwipeUITests/testTerminalSwipe

screen() { w term read "$P2" --timeout 0 2>/dev/null; }
if step fresh; then
  sleep 2
  ack fresh
fi
if step on-terminal; then
  w term send "$P2" 'seq 1 200' --enter >/dev/null
  sleep 2
  if screen | grep -q 200; then ok "the terminal has its lines"; else fail "the terminal has its lines" "$(screen | tail -5)"; fi
  ack on-terminal
fi
if step scrolled; then
  shot="$SHOTS/terminal-swipe-scrolled.png"
  xcrun simctl io "$UDID" screenshot "$shot" >/dev/null 2>&1
  text="$(swift "$(dirname "${BASH_SOURCE[0]}")/ocr.swift" "$shot" 2>/dev/null)"
  if grep -qw 170 <<<"$text" && ! grep -qw 200 <<<"$text"; then ok "an up and down drag scrolled the history"
  else fail "an up and down drag scrolled the history" "$(tr '\n' ' ' <<<"$text")"; fi
  ack scrolled
fi
step back-on-terminal && ack back-on-terminal
if step full-screen; then
  # The alternate screen, as less or a pager has it.
  w term send "$P2" "printf '\033[?1049h'; echo full-screen; read x; printf '\033[?1049l'" --enter >/dev/null
  sleep 2
  ack full-screen
fi
if step select; then
  w term send "$P2" "" --enter >/dev/null
  sleep 1
  w term send "$P2" 'clear; for i in $(seq 40); do echo select-me select-me select-me; done' --enter >/dev/null
  sleep 2
  ack select
fi
if step selected; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/terminal-swipe-selected.png" >/dev/null 2>&1
  ack selected
fi
if step captured; then
  # Mouse reporting on, and cat shows what the program is sent.
  w term send "$P2" "clear; printf '\033[?1000h\033[?1006h'; cat -v" --enter >/dev/null
  sleep 2
  ack captured
fi
if step kept; then
  # SGR buttons 66 and 67 are the wheel turned left and right.
  if screen | grep -Eq '\[<6[67];'; then ok "the program got the sideways scroll"; else fail "the program got the sideways scroll" "$(screen | tail -5)"; fi
  ack kept
fi
ios_ui_finish terminal-swipe
finish
