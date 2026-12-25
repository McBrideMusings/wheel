#!/usr/bin/env bash
# § iOS Add Remote Host, tailnet route: a fresh install adds a real wheeld by its tailnet node's
# address (https://<node>.<tailnet>.ts.net) with no pairing code, and home lists it (ADR-0062).
# Drives AddHostUITests/testAddATailnetHost on a pool simulator, which reaches the tailnet through
# this Mac's Tailscale; the node must admit this Mac's Tailscale login (its owner, or
# server.tailnet.allow). The node enrolls the simulator as a device named after it.
#
# Needs WHEEL_IOS_DERIVED_DATA (a build-for-testing of WheelPhone for the simulator) and
# WHEEL_TAILNET_ADDRESS. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

ADDRESS="${WHEEL_TAILNET_ADDRESS:?set WHEEL_TAILNET_ADDRESS to a wheeld tailnet node, https://<node>.<tailnet>.ts.net}"
NODE="${ADDRESS#https://}"; NODE="${NODE%%/*}"
PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
# ios_ui_start mints a code from a local wheeld; this test never uses it.
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

ios_ui_start AddHostUITests/testAddATailnetHost WHEEL_TAILNET_ADDRESS="$ADDRESS"
for _ in $(seq 1 240); do grep -qE "Test Suite 'Selected tests' (passed|failed)" "$SCR/xcodebuild.log" && break; sleep 0.5; done
plog . || true
check "the phone dialled the node's /ws with no code" grep -q "pairing with tailnet node wss://$NODE/ws" "$PLOG"
check "the node paired the phone" grep -q "paired with wss://$NODE/ws" "$PLOG"
ios_ui_finish addtailnet
finish
