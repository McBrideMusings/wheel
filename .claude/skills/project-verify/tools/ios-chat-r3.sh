#!/usr/bin/env bash
# Phone agent chat, Racks R3 (wheel-grl9.2.4): the header's back button, plain title and panes pill; a composer
# whose action button is Voice when idle and empty, Send with a draft, Stop while the agent works and gone while a
# permission waits; the "Queue for after this turn…" placeholder while it works; the permission card above the
# composer, never in the transcript, with "Waiting on you" in the status line; 36pt tool rows. Driven with real taps by
# WheelPhoneUITests/ChatR3UITests against this script's own wheeld. At each step the test writes `$SYNC/step-<name>`;
# this script makes the agent work or ask, checks wheeld and phone.log, then acks.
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
P2="$(w pane split "$P1" right)"
w pane start "$P1" agent >/dev/null
w pane start "$P2" terminal >/dev/null
w pane rename "$P1" "Fix the parser" >/dev/null
w pane focus "$P1" >/dev/null

status_of() { w space ls | jq -r --arg p "$1" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
wait_status() { local i; for i in $(seq 1 60); do [ "$(status_of "$P1")" = "$1" ] && return 0; sleep 0.25; done; return 1; }

ios_ui_start ChatR3UITests/testChat

if step idle; then
  ack idle
fi
if step sent; then
  wait_status idle
  w agent send "$P1" "hold first 20000 then answer" >/dev/null 2>&1 &
  wait_status working
  eq "$P1 works" "$(status_of "$P1")" working
  ack sent
fi
if step stopped; then
  wait_status idle
  eq "Stop ended the turn" "$(status_of "$P1")" idle
  w agent send "$P1" "permission described long" >/dev/null 2>&1 &
  wait_status needs_you
  eq "$P1 needs the person" "$(status_of "$P1")" needs_you
  ack stopped
fi
if step allowed; then
  eq "no request waits" "$(w perm list | jq length)" 0
  check "phone.log has the card's request" plog "permission card "
  ack allowed
fi
if step done; then
  check "phone.log has the panes button's tap" plog "page header: panes"
  ack done
fi
ios_ui_finish chat
finish
