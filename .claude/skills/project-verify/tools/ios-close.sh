#!/usr/bin/env bash
# The phone page's ⋯ and its close warning, with real taps by WheelPhoneUITests/CloseUITests: an idle shell closes
# at once, a running program and then the whole space are asked about first.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
P3="$(w pane split "$P2" right)"
w pane start "$P1" agent >/dev/null
w pane start "$P2" terminal >/dev/null
w pane start "$P3" terminal >/dev/null
w pane focus "$P1" >/dev/null
TERM3="$(w space ls | jq -r --arg p "$P3" '.. | objects | select(.id? == $p and .node? == "pane") | .term')"
w term send "$TERM3" 'sleep 300' --enter >/dev/null

has_pane() { w space ls | jq -e --arg p "$1" '[.. | objects | select(.id? == $p)] | length > 0' >/dev/null; }

ios_ui_start CloseUITests/testClose

if step idle; then
  w pane focus "$P2" >/dev/null
  ack idle
fi
if step closed; then
  has_pane "$P2"; eq "the idle shell's pane is gone" "$?" 1
  w pane focus "$P3" >/dev/null
  ack closed
fi
if step cancelled; then
  has_pane "$P3"; eq "Cancel keeps the running pane" "$?" 0
  ack cancelled
fi
if step space-closed; then
  has_pane "$P1"; eq "the confirmed close took the space" "$?" 1
  ack space-closed
fi

ios_ui_finish close
finish
