#!/usr/bin/env bash
# Phone pane pill (wheel-grl9.2.1): one item per page at one fixed rect on the chat, terminal, browser and artifact
# pages, an orange dot on a pane that needs you, hidden while the keyboard is up, 44pt hit areas, and a + whose menu
# makes a pane beside the shown one. Driven with real taps by WheelPhoneUITests/PanePillUITests against this script's
# own wheeld. At each step the test writes `$SYNC/step-<name>`; this script checks wheeld and phone.log, then acks.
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
P3="$(w pane split "$P2" right)"
P4="$(w pane split "$P3" right)"
w pane start "$P1" agent >/dev/null
w pane start "$P2" terminal >/dev/null
w pane kind "$P3" browser --page "$(BASE)/" >/dev/null
( cd "$SCR/wheel" && w artifact new dash --space "$S" >/dev/null )
w pane kind "$P4" web --artifact dash >/dev/null
w pane focus "$P1" >/dev/null

phone_pane() { w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .pane // "none"'; }
expect_phone() {
  local i
  for i in $(seq 1 20); do [ "$(phone_pane)" = "$2" ] && break; sleep 0.25; done
  eq "$1" "$(phone_pane)" "$2"
}
status_of() { w space ls | jq -r --arg p "$1" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
panes_in_order() { w space ls | jq -c --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane") | .id]'; }

ios_ui_start PanePillUITests/testPanePill "WHEEL_PANES=$P1,$P2,$P3,$P4"

n=0
for p in "$P1" "$P2" "$P3" "$P4"; do
  n=$((n + 1))
  if step "page-$n"; then
    expect_phone "a tap on item $n shows $p" "$p"
    # The browser's page has no pill, so it is reached by a swipe, never a tap.
    [ "$n" = 3 ] || check "phone.log has the tap on $p" plog "pane pill: tap $p"
    ack "page-$n"
  fi
done
if step swiped; then
  expect_phone "back on $P1" "$P1"
  plog . # sets PLOG here: `check` runs plog in a subshell
  # The drawn rect, as the app laid it out: "pane pill at X,Y WxH on a SWxSH screen, 4 items".
  rects="$(grep -o 'pane pill at [0-9]*,[0-9]* [0-9]*x[0-9]* on a [0-9]*x[0-9]* screen, 4 items' "$PLOG" | sort -u)"
  eq "one drawn rect over the four pages" "$(echo "$rects" | wc -l | tr -d ' ')" 1
  read -r x y w h sw sh <<<"$(echo "$rects" | sed -E 's/pane pill at ([0-9]+),([0-9]+) ([0-9]+)x([0-9]+) on a ([0-9]+)x([0-9]+).*/\1 \2 \3 \4 \5 \6/')"
  echo "pill drawn at $x,$y ${w}x$h on a ${sw}x$sh screen"
  eq "the capsule and + are centred" "$((2 * x + w))" "$sw"
  eq "the pill's bottom is 30 from the screen's" "$((sh - y - h))" 30
  eq "the bar is 36 tall" "$h" 36
  eq "four 40pt items, 2pt gaps, 3pt insets, an 8pt gap and a 36pt +" "$w" "$((3 + 4 * 40 + 3 * 2 + 3 + 8 + 36))"
  ack swiped
fi
if step needs-you; then
  w agent send "$P1" "permission described" >/dev/null &
  for _ in $(seq 1 40); do [ "$(status_of "$P1")" = needs_you ] && break; sleep 0.25; done
  eq "$P1 needs the person" "$(status_of "$P1")" needs_you
  ack needs-you
fi
if step dotted; then
  w perm list | jq -r '.[].id' | while read -r id; do w perm answer "$id" allow >/dev/null; done
  ack dotted
fi
if step hit-area; then
  expect_phone "the taps beside the items reached $P4" "$P4"
  ack hit-area
fi
if step made; then
  order="$(panes_in_order)"
  NEW="$(echo "$order" | jq -r '.[1]')"
  eq "the grid has five panes" "$(echo "$order" | jq length)" 5
  eq "the new pane is right of $P1" "$(echo "$order" | jq -r '.[0]')" "$P1"
  for _ in $(seq 1 40); do [ "$(w pane ls --json | jq -r --arg p "$NEW" '.[] | select(.pane==$p) | .kind')" = terminal ] && break; sleep 0.25; done
  eq "$NEW is a terminal" "$(w pane ls --json | jq -r --arg p "$NEW" '.[] | select(.pane==$p) | .kind')" terminal
  check "phone.log has the menu's pick" plog "new pane beside $P1: terminal"
  expect_phone "the phone shows $NEW" "$NEW"
  ack made
fi
if step keyboard-up; then
  check "phone.log says the pill hid" plog "pane pill hidden: keyboard up"
  ack keyboard-up
fi
if step keyboard-down; then
  check "phone.log says the pill came back" plog "pane pill shown"
  eq "the pill never drew elsewhere, keyboard steps included" "$(grep -o 'pane pill at [0-9]*,[0-9]* [0-9]*x[0-9]* on a [0-9x]* screen, 5 items' "$PLOG" | sort -u | wc -l | tr -d ' ')" 1
  ack keyboard-down
fi
ios_ui_finish pill
