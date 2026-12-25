#!/usr/bin/env bash
# § 2c-focus, Mac (wheel-lbm5h): focus moved without a press in the pane sends a ring from the pane
# it left to the one it is on. Driven in the hidden app with the animation slowed 20 times, so the
# ring can be read and pictured in flight; a browser pane is among the three, whose native view the
# ring and the focused border are cut through. $WHEEL_SHOTS keeps the pictures.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR}"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj"
w space new --dir "$SCR/proj" >/dev/null
A="$(w space ls | jget spaces.0.root.id)"
B="$(w pane split "$A" right)"
C="$(w pane split "$B" down)"

launch_app WHEEL_SLOW_ANIMATIONS=20
check "the app connects" wait_st '.connection == "connected"' 20
check "the three panes are drawn" wait_st ".panes[\"$C\"] != null" 10
jump() { app_post "/pane/focused?pane=$1" >/dev/null; }
# shot <name>: a picture of the window.
shot() { app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null; }

jump "$A"; sleep 1
before="$(st .focus_ring.started)"
jump "$C"
check "a jump starts a ring" wait_st ".focus_ring.started == $((before + 1)) and .focus_ring.frame != null" 5
first="$(st -c .focus_ring.frame.rect)"
sleep 2
later="$(st -c .focus_ring.frame.rect)"
check "the ring moves" test "$first" != "$later"
shot flight
check "the ring ends" wait_st '.focus_ring.frame == null' 15
shot rest-bottom-right

# Focusing the pane that has the keyboard moves nothing.
jump "$C"; sleep 0.5
check "the same pane starts no ring" wait_st ".focus_ring.started == $((before + 1))" 2
# The keys that move focus send one too.
app_key cmd+bracket_left >/dev/null
check "cmd+[ starts a ring" wait_st ".focus_ring.started == $((before + 2))" 5

# A link in a chat reply to a pane of the same space, clicked.
w pane start "$A" agent --message "[the bottom pane](wheel://pane/$C)" >/dev/null
AG="$(w space ls | jq -r --arg p "$A" '[.spaces[].root | .. | select(.id? == $p)][0].agent')"
jump "$A"; sleep 2
linked="$(st .focus_ring.started)"
click() { app_post "/link?agent=$AG&label=the%20bottom%20pane&do=click" >/dev/null; }
check "the reply draws its pane link" poll 20 click
check "a clicked pane link starts a ring" wait_st ".focus_ring.started == $((linked + 1))" 5
sleep 3
shot rest-after-link

printf '<body style="background:white">page</body>' >"$SCR/proj/page.html"
expect_exit 0 "the top pane shows a web page" w pane kind "$B" browser --page "$SCR/proj/page.html"
sleep 2
jump "$A"; sleep 1
jump "$B"
check "the ring travels to the web page's pane" wait_st '.focus_ring.frame != null' 5
sleep 3
shot flight-web
check "it ends" wait_st '.focus_ring.frame == null' 15
shot rest-web

# Switching spaces hands the keyboard to a pane of the new one, with no ring.
S1="$(w space ls | jq -r --arg p "$A" '.spaces[] | select([.root | .. | .id?] | index($p)) | .id')"
S2="$(w space new --dir "$SCR/proj")"
sleep 1
switched="$(st .focus_ring.started)"
app_post "/focus?space=$S2" >/dev/null; sleep 1
app_post "/focus?space=$S1" >/dev/null; sleep 1
app_post "/focus?space=$S2" >/dev/null; sleep 1
check "switching spaces starts no ring" wait_st ".active == \"$S2\" and .focus_ring.started == $switched" 3

check "the app is still up" app_get /state
finish
