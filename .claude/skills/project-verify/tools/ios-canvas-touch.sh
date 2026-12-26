#!/usr/bin/env bash
# Phone canvas touch (wheel-b1a9o.10): a drawn Canvas with on_pointer gets one finger as down/drag/up, two fingers as
# wheel, a pinch as magnify, and a touch iOS cancels as a cancelled up; a touch that starts on it moves neither the
# page nor the pager, and one that starts on the header or the rows still does. Driven with real fingers by
# WheelPhoneUITests/CanvasTouchUITests against this script's own wheeld and the fixture tools/fixtures/plugins/touch,
# whose state the phone writes to phone.log. At each step the test writes `$SYNC/step-<name>`; this script checks the
# state, then acknowledges.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/.wheel/plugins/touch"
cp "$REPO/tools/fixtures/plugins/touch/wheel-plugin.toml" "$REPO/tools/fixtures/plugins/touch/main.luau" "$PROJ/.wheel/plugins/touch/"
S="$(w space new --dir "$PROJ")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
w pane kind "$P1" plugin --plugin touch --plugin-pane main >/dev/null
w pane start "$P2" agent >/dev/null
w pane focus "$P1" >/dev/null

# st <key>: the fixture's state value in the last line phone.log has for the pane.
st() {
  plog . || return 1
  grep -- "plugin pane $P1: touch/main.luau" "$PLOG" | tail -1 | sed 's/.*, state //' | jq -r --arg k "$1" '.[$k]'
}
state() { plog . && grep -- "plugin pane $P1: touch/main.luau" "$PLOG" | tail -1 | sed 's/.*, state //'; }
# num <desc> <key> <op> <value>: the state's number compares as said.
num() {
  local v; v="$(st "$2")"
  if [ -n "$v" ] && [ "$v" != null ] && awk -v a="$v" -v b="$4" "BEGIN { exit !(a $3 b) }"; then ok "$1 ($2 = $v)"; else fail "$1" "$2 = $v, wanted $3 $4; state $(state)"; fi
}
abs_over() {
  local v; v="$(st "$2")"; v="${v#-}"
  if [ -n "$v" ] && [ "$v" != null ] && [ "${v%%.*}" -gt "$3" ] 2>/dev/null; then ok "$1 (|$2| = $v)"; else fail "$1" "|$2| = $v, wanted over $3; state $(state)"; fi
}

ios_ui_start CanvasTouchUITests/testCanvasOwnsItsTouches

if step loaded; then
  check "the phone runs the touch fixture" poll 30 plog "plugin pane $P1: touch/main.luau, reloads 0, error none"
  ack loaded
fi
if step one-finger; then
  sleep 0.5
  num "case 1: two one-finger drags sent two downs" d == 2
  num "case 1: they sent drag steps" g ">" 4
  num "case 1: and two ups" u == 2
  num "case 1: neither press was cancelled" c == 0
  num "case 1: one finger sent no wheel" w == 0
  ack one-finger
fi
if step two-finger; then
  sleep 0.5
  num "case 2: two fingers sent wheel events" w ">" 4
  abs_over "case 2: the pan up the Canvas summed over 100 pt of dy" wy 100
  abs_over "case 2: the pan across the Canvas summed over 100 pt of dx" wx 100
  num "case 2: each second finger ended its press with a cancelled up" c == 2
  num "case 2: no finger left the Canvas's coordinates" out == 0
  ack two-finger
fi
if step pinch; then
  sleep 0.5
  num "case 3: the pinch sent magnify events" m ">" 4
  num "case 3: fingers from 60 pt apart to 240 pt apart read a scale over 3" mag ">" 3
  num "case 3: three two-finger gestures began" b == 3
  num "case 3: and three ended" e == 3
  num "case 3: its second finger cancelled the press too (cancelled ups now 3)" c == 3
  num "case 3: every centre lay inside the Canvas" out == 0
  ack pinch
fi
if step scrolled; then
  ok "case 4: a drag on the header changed pane, a swipe on the agent page came back, a drag on the rows scrolled the page"
  ack scrolled
fi
if step outside; then
  sleep 0.5
  num "case 4: the drags outside the Canvas sent it no press (downs still 5)" d == 5
  ok "case 4: a sideways drag on the rows changed pane"
  ack outside
fi
if step drag-view; then
  sleep 0.5
  num "case 4: the drags on the view with a drag gesture reached it, and neither left the page" x ">" 0
  ack drag-view
fi
if step holding; then
  held() { [ "$(st d)" = 6 ]; }
  check "case 5: the held finger sent a down" poll 40 held
  # Another app comes to the front under the finger, so iOS cancels the touch.
  OTHER=""
  for id in com.apple.Preferences com.apple.mobilesafari com.apple.Maps com.apple.mobileslideshow; do
    xcrun simctl launch "$UDID" "$id" >/dev/null 2>&1 && { OTHER="$id"; break; }
  done
  if [ -n "$OTHER" ]; then ok "case 5: $OTHER came to the front"; else fail "case 5: no other app could be launched on the simulator"; fi
fi
if step cancelled; then
  sleep 0.5
  num "case 5: the cancelled touch sent an up" u == 6
  num "case 5: marked cancelled (cancelled ups 3 to 4)" c == 4
  ack cancelled
fi
if step after; then
  sleep 0.5
  num "case 5: the next touch sent a down" d == 7
  num "case 5: and its own up, not cancelled" u == 7
  num "case 5: cancelled ups still 4" c == 4
  ack after
fi
[ -n "${WHEEL_SHOTS:-}" ] && xcrun simctl io "$UDID" screenshot "$SHOTS/canvas-touch-end.png" >/dev/null 2>&1
ios_ui_finish canvas-touch
finish
