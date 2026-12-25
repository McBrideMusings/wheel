#!/usr/bin/env bash
# Phone agent chat draws the reply as it streams in (wheel-622r): the fake agent's "work gaps" turn sends its reply
# `The tests pass. Nothing else needs changing.` in three parts 2.5 s apart, and WheelPhoneUITests/ChatStreamUITests
# finds the first part on screen while Stop still shows and before the last part has arrived. At each step the test
# writes `$SYNC/step-<name>`; this script makes the agent work, checks wheeld, then acks.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/wheel"
S="$(w space new --dir "$SCR/wheel")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane start "$P1" agent >/dev/null
w pane focus "$P1" >/dev/null

status_of() { w space ls | jq -r --arg p "$1" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
wait_status() { local i; for i in $(seq 1 60); do [ "$(status_of "$P1")" = "$1" ] && return 0; sleep 0.25; done; return 1; }

ios_ui_start ChatStreamUITests/testReplyStreams

if step ready; then
  wait_status idle
  w agent send "$P1" "work gaps" >/dev/null 2>&1 &
  wait_status working
  eq "$P1 works" "$(status_of "$P1")" working
  ack ready
fi
if step done; then
  wait_status idle
  eq "the turn ended" "$(status_of "$P1")" idle
  ack done
fi
ios_ui_finish stream
finish
