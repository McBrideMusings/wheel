#!/usr/bin/env bash
# Phone message box: typing, delete, a pasted link drawing as a chip, Shift-Return for a new line, Command-Return and
# Return sending, and a link typed by hand staying text. Driven with real keys by
# WheelPhoneUITests/ComposerLinkUITests against this script's own wheeld; this script checks what the agent received.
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

ios_ui_start ComposerLinkUITests/testTypingPasteAndKeys

got() { w agent read "$P1" 2>/dev/null | grep -qF -- "$1"; }
if step sent; then
  check "the agent got the pasted link in full" poll 40 got "see https://example.com/a/page now"
  ack sent
fi
if step typed; then
  check "the agent got the typed link" poll 40 got "https://example.com/typed"
  ack typed
fi
ios_ui_finish composer-link
finish
