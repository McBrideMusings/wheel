#!/usr/bin/env bash
# Phone browser beside another page: a browser loaded while an agent's page is on screen is told its
# whole height before and after it is swiped to, as is a backgrounded browser opened from its list,
# its height and bottom inset stay the same as it slides in, the agent's composer clears the keyboard and the home indicator, and every page header is drawn at
# one height as the pages slide. Driven
# by WheelPhoneUITests/BrowserBesideUITests against this script's own wheeld.
#
# FIT=cover gives the page `viewport-fit=cover`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

SITE="$SCR/site"
mkdir -p "$SITE" "$SCR/proj"
# `told` lists each innerHeight and bottom inset the page has had.
cat >"$SITE/index.html" <<HTML
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1${FIT:+,viewport-fit=$FIT}"><style>html,body{margin:0}#d{height:100dvh;background:#0a0;font-size:40px}
#foot{position:fixed;visibility:hidden;height:env(safe-area-inset-bottom)}</style><div id=d>TOP</div><div id=foot></div>
<script>var told=[];(function look(){var v=innerHeight+"/"+foot.offsetHeight;if(told[told.length-1]!==v)told.push(v);requestAnimationFrame(look)})()</script>
HTML
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SITE" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
trap 'kill "$SITE_PID" 2>/dev/null; ios_cleanup' EXIT
check "the page serves on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/"

S="$(w space new --dir "$SCR/proj")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
P3="$(w pane split "$P2" right)"
# The agent is the first page, the one the phone opens on; the browser beside it loads off screen.
w pane start "$P1" agent >/dev/null
for p in "$P2" "$P3"; do w pane kind "$p" browser --page "http://localhost:$SPORT/index.html" >/dev/null; done
w pane background "$P3" >/dev/null

# innerHeight equals 100dvh, with neither the page nor its visual viewport scrolled.
view() { w pane eval "$1" '[innerHeight === d.offsetHeight, visualViewport.height === d.offsetHeight, visualViewport.offsetTop, scrollY].join(" ")' --on phone 2>&1; }
whole() { [ "$(view "$1")" = '"true true 0 0"' ]; }

ios_ui_start BrowserBesideUITests/testBrowserBesideAnotherPage

if step agent; then
  check "the phone is on the agent's page" test "$(w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .pane')" = "$P1"
  check "a browser loaded beside it is told its whole height" poll 30 whole "$P2"
  xcrun simctl io "$UDID" screenshot "$SHOTS/browser-beside-agent.png" >/dev/null 2>&1
  ack agent
fi
if step browser; then
  check "the swipe reached the browser" test "$(w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .pane')" = "$P2"
  # A page the phone has not drawn yet is 0 high.
  told="$(w pane eval "$P2" 'told.filter(function (v) { return v[0] !== "0" }).join(" ")' --on phone 2>&1)"
  check "its height and bottom inset stayed the same as it slid in: $told" test "$(echo "$told" | wc -w | tr -d ' ')" = 1
  check "swiped to, it still is told its whole height" poll 10 whole "$P2"
  xcrun simctl io "$UDID" screenshot "$SHOTS/browser-beside-grid.png" >/dev/null 2>&1
  ack browser
fi
if step tray; then
  check "a backgrounded browser opened from its list is told its whole height" poll 30 whole "$P3"
  xcrun simctl io "$UDID" screenshot "$SHOTS/browser-beside-tray.png" >/dev/null 2>&1
  ack tray
fi
ios_ui_finish browser-beside
# From the keyboard's closing on, which covers every slide: as a keyboard rises SwiftUI lays the page out once more
# than it draws it.
heights="$(sed -n '/composer: keyboard down/,$p' "$PLOG" 2>/dev/null | grep -o 'page header at y -*[0-9]*' | awk '{print $NF}' | sort -un | tr '\n' ' ')"
check "every page header was drawn at one height, below the status bar (y: $heights)" test "$(echo $heights | wc -w | tr -d ' ')" = 1 -a "${heights%% *}" -gt 0
finish
