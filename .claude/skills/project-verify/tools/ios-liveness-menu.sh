#!/usr/bin/env bash
# The phone's pane menu against a wheeld that stops answering (wheel-pavf), with real taps by
# WheelPhoneUITests/LivenessUITests: every item that asks wheeld is on while it answers and off once it is frozen
# with `SIGSTOP`, and Pin and Settings stay on.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
w space new "$SCR/proj" >/dev/null

ios_ui_start LivenessUITests/testMenuTurnsOffWithASilentServer

if step freeze; then
  kill -STOP "$DPID"
  ack freeze
fi

ios_ui_finish menu
