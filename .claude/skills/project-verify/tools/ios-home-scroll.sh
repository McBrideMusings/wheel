#!/usr/bin/env bash
# iPhone home keeps its scroll position (wheel-j91c1.1): twenty spaces make home scroll; WheelPhoneUITests/HomeUITests/
# testHomeKeepsScroll scrolls it, opens a space, goes back and asserts the same row sits at the same place. Shots go to
# $WHEEL_SHOTS (default $SCR/shots). Needs WHEEL_IOS_DERIVED_DATA (project-verify § iPhone home). Run with
# `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

for i in $(seq -w 1 20); do mkdir -p "$SCR/sp$i"; w space new --dir "$SCR/sp$i" >/dev/null; done
ios_ui_start HomeUITests/testHomeKeepsScroll
ios_ui_finish home
finish
