#!/usr/bin/env bash
# Phone message box: `/` opens the command list, typed letters filter it, a tap inserts the command, and a command
# typed after other words keeps them. Driven with real taps and keys by WheelPhoneUITests/SlashListUITests against
# this script's own wheeld and fake agent, which accepts clear, compact and review.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator. Run with
# `env -u WHEEL_SPACE -u WHEEL_PANE`.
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

ios_ui_start SlashListUITests/testSlashOpensFiltersAndInserts
ios_ui_finish slash-list
finish
