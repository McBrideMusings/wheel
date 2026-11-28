#!/usr/bin/env bash
# wheel-xkuy: a terminal that is not on screen but still holds the keyboard does not pull the
# window back to its space, and wheeld lists the window's own view (`wheel client ls`): the space it
# shows and the focused pane of that space only. A second window reports its own space and pane.
# Drives the real Mac app through its debug server against this script's own daemon.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 3))
A=${IDS[0]} B=${IDS[1]} C=${IDS[2]}
pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
PA="$(pane_of "$A")" PB="$(pane_of "$B")" PC="$(pane_of "$C")"
for p in "$PA" "$PB" "$PC"; do w pane kind "$p" terminal >/dev/null; done

launch_app
wait_st '.window_info.windows.windows | length == 1' 20
W1="$(win_ids | head -1)"
app_post "/focus?space=$A" >/dev/null
sleep 0.5
app_post "/focus?space=$B" >/dev/null
check "B is shown" wait_st ".active == \"$B\"" 5
# A's terminal is hidden and reports the keyboard (what its view taking focus does).
app_post "/pane/focused?pane=$PA" >/dev/null
sleep 2
eq "a hidden terminal's focus leaves B shown in the window" "$(st '.window_info.windows.windows[0].active')" "$B"
eq "and the app's shown space is still B" "$(st .active)" "$B"

# The app reported the window's view to wheeld: B, and B's focused pane (wheeld keeps no active space).
view_of() { w client ls --json | jq -r --arg s "$1" '[.[].windows[] | select(.space == $s)] | length'; }
check "wheeld lists a window of the app showing B" poll 5 test "$(view_of "$B")" -ge 1
eq "the hidden terminal's pane is not the pane reported for B" \
  "$(w client ls --json | jq -r --arg s "$B" --arg p "$PA" '[.[].windows[] | select(.space == $s and .pane == $p)] | length')" "0"

# Two windows: each reports its own space; a focus in the visible pane of the second shows C there only.
app_post "/action?id=new-window" >/dev/null
check "a second window opens" wait_st '.window_info.windows.windows | length == 2' 10
W2="$(win_ids | grep -vx "$W1" | head -1)"
app_post "/focus?space=$C&window=$W2" >/dev/null
check "the second window shows C" wait_st ".window_info.windows.windows[] | select(.id == \"$W2\") | .active == \"$C\"" 10
app_post "/focus?space=$B&window=$W1" >/dev/null
app_post "/pane/focused?pane=$PC&window=$W2" >/dev/null
sleep 1
check "wheeld lists a window showing C, with C's pane" poll 5 test "$(w client ls --json | jq -r --arg s "$C" --arg p "$PC" '[.[].windows[] | select(.space == $s and .pane == $p)] | length')" -ge 1
eq "...and one still showing B" "$(view_of "$B")" "1"
finish
