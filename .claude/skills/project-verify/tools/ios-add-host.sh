#!/usr/bin/env bash
# § iOS Add Remote Host: home with no host, then a host added by its https address and pairing code
# (ADR-0062). Drives AddHostUITests on a pool simulator against this script's own daemon.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone for the simulator.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/notes"
w space new --dir "$SCR/notes" >/dev/null

ios_ui_start AddHostUITests/testAddAHostByAddress \
  WHEEL_ADDRESS="https://127.0.0.1:$RPORT" WHEEL_CODE="$(w remote pair --address 127.0.0.1)"
check "the daemon paired the phone" poll 400 grep -q "paired a device" "$(LOG)"
if step paired; then
  stop_daemon
  find "$INST" -maxdepth 2 -name '*.pem' -delete
  start_daemon "${DARGS[@]}"
  w remote pair --address 127.0.0.1 >"$SYNC/code"
  ack paired
fi
ios_ui_finish addhost
finish
