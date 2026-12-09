#!/usr/bin/env bash
# wheel-44rs: a press anywhere in a pane focuses it, whatever the pane shows. A page or a browser
# takes the press in its own native view, which reports it to the GPUI view, so the focus still
# moves. Each click is a real NSEvent pair sent through the window's own views (`POST /pane/click`),
# at the middle of a pane's body or header; the focus is the window's (`/state .focus_key`).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
shot() { [ -z "${WHEEL_SHOTS:-}" ] || { mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/pane-click-$1.png" >/dev/null && echo "     shot $WHEEL_SHOTS/pane-click-$1.png"; }; }

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/alpha/site" "$SCR/beta"
printf '<html><body style="margin:0;height:100vh">page</body></html>\n' >"$SCR/alpha/site/index.html"
printf '[artifacts.site]\npath = "site"\n' >"$SCR/alpha/wheel.toml"
A="$(w space new --dir "$SCR/alpha")"
launch_app
wait_st --arg s "$A" '.active == $s' 20
AGENT="$(st --arg s "$A" '.spaces[] | select(.id==$s) | .panes[0]')"
app_post "/start?pane=$AGENT&kind=agent&agent=claude" >/dev/null
wait_st --arg p "$AGENT" '.panes[$p].kind == "agent"' 15

# agent | web / browser, then terminal | empty under the agent.
WEB="$(w pane split "$AGENT" right)"; w pane kind "$WEB" web --artifact site >/dev/null
BROWSER="$(w pane split "$WEB" down)"; w pane kind "$BROWSER" browser --page https://example.com >/dev/null
TERM_P="$(w pane split "$AGENT" down)"; w pane kind "$TERM_P" terminal >/dev/null
EMPTY="$(w pane split "$TERM_P" right)"
wait_st --arg w "$WEB" --arg b "$BROWSER" --arg e "$EMPTY" '.panes[$w].kind == "web" and .panes[$b].kind == "browser" and .panes[$e].frame != null' 15
wait_st --arg w "$WEB" --arg b "$BROWSER" '.panes[$w].native and .panes[$b].native' 15
sleep 1.5

focused() { st '.focus_key'; }
click() { app_post "/pane/click?$1" | jq -r .pane; }

# Start from the empty pane, then click each other kind's body, then each kind's header.
app_post "/pane/focused?pane=$EMPTY" >/dev/null
wait_st --arg p "$EMPTY" '.focus_key == $p' 5
shot before
for at in body header; do
  for p in "$AGENT" "$WEB" "$BROWSER" "$TERM_P" "$EMPTY"; do
    kind="$(st --arg p "$p" '.panes[$p].kind')"
    eq "the click on the $kind pane's $at lands on it" "$(click "pane=$p&at=$at")" "$p"
    check "a click on the $kind pane's $at focuses it" wait_st --arg p "$p" '.focus_key == $p' 5
    [ "$p" = "$WEB" ] && [ "$at" = body ] && shot web-clicked
  done
done
eq "the app logs each click with its pane" "$(st --arg p "$BROWSER" 'any(.log[]; startswith("pane click \($p) at "))')" true

# The command palette over the grid: a click under it leaves the focus where it was.
app_post "/palette?action=open&mode=root" >/dev/null
wait_st '.palette.open' 5
click "pane=$WEB" >/dev/null
sleep 1
eq "with the palette open a click leaves the focus" "$(focused)" "$EMPTY"
app_post "/palette?action=close" >/dev/null
wait_st '.palette.open | not' 5

# A zoomed pane: the others sit hidden under it, so a click where one was lands on the zoomed one.
# The point comes from the frame, not a click: a click's focus report could land after the zoom.
AT="$(st --arg p "$WEB" '.panes[$p].frame | "x=\(.[0] + .[2] / 2)&y=\(.[1] + .[3] / 2)"')"
app_post "/pane/focused?pane=$AGENT" >/dev/null
app_post "/action?id=zoom-pane" >/dev/null
wait_st --arg p "$AGENT" '.grid_motion.zoomed == $p and (.grid_motion.moving | not)' 5
sleep 1
eq "while the agent is zoomed a click where the page was lands on the agent" "$(click "$AT")" "$AGENT"
sleep 1
eq "...and leaves the focus on it" "$(focused)" "$AGENT"
app_post "/action?id=zoom-pane" >/dev/null
wait_st '.grid_motion.zoomed == null and (.grid_motion.moving | not)' 5

# A little window: a click in its other pane focuses that pane there.
B="$(w space new --dir "$SCR/beta")"
BT="$(w space ls | jq -r --arg s "$B" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane kind "$BT" terminal >/dev/null
BW="$(w pane split "$BT" right)"
wait_st --arg s "$B" '[.spaces[] | select(.id==$s) | .panes[]] | length == 2' 10
app_post "/little?action=open&space=$B" >/dev/null
wait_st --arg s "$B" '[.window_info.little.littles[] | select(.space == $s)] | length == 1' 10
LITTLE="$(st --arg s "$B" '.window_info.little.littles[] | select(.space == $s) | .id')"
lst() { app_get "/state?window=$LITTLE" | jq -r "$@"; }
drawn() { [ "$(lst --arg p "$BW" '.panes[$p].frame != null')" = true ]; }
check "the little window draws both panes" poll 10 drawn
app_post "/pane/focused?pane=$BT&window=$LITTLE" >/dev/null
eq "a click in the little window lands on its empty pane" "$(click "pane=$BW&window=$LITTLE")" "$BW"
sleep 1
eq "...and focuses it" "$(lst '.focus_key')" "$BW"
finish
