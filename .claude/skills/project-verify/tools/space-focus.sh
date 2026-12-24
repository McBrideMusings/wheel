#!/usr/bin/env bash
# § 4 New spaces and focus (ADR-0014): every space is a tab of its session's window, nothing but an
# explicit focus shows a space or focuses a pane, and a space closes with its last pane. Drives the
# real Mac app through its debug server against this script's own daemon.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
S1="$(mkspaces 1)"
launch_app
check "the app connects with the one space in its window" wait_st ".window_info.windows.windows[0].spaces | map(.id) == [\"$S1\"]" 20
pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id == $s) | [.root | .. | select(.node? == "pane")][0].id'; }
gone() { [ "$(w space ls | jq --arg s "$1" '[.spaces[] | select(.id == $s)] | length')" = 0 ]; }
win_spaces() { st -c '[.window_info.windows.windows[0].spaces[].id]'; }
shown() { st '.window_info.windows.windows[0].active'; }
focus_of() { st '.focus_key'; }

# Nothing but an explicit focus shows a space or focuses a pane (ADR-0014).
T="$(w space new --dir "$SCR/proj1" --name "tab check")"
check "a new space joins the focused window as a tab" wait_st ".window_info.windows.windows[0].spaces | map(.id) | index(\"$T\") != null" 10
eq "and the window still shows the first space" "$(shown)" "$S1"
PT="$(pane_of "$T")"
PS1="$(pane_of "$S1")"
FOCUS1="$(focus_of)"
w pane split "$PT" right >/dev/null
sleep 1
eq "a split in another space leaves the first space shown" "$(shown)" "$S1"
eq "and leaves its focused pane focused" "$(focus_of)" "$FOCUS1"
eq "and the first space keeps its pane" "$(pane_of "$S1")" "$PS1"
eq "and leaves the other space's first pane where it was" "$(pane_of "$T")" "$PT"
F="$(w space new --dir "$SCR/proj1" --name "focus check" --focus)"
check "space new --focus shows the new space" wait_st ".window_info.windows.windows[0].active == \"$F\"" 10
PF="$(pane_of "$F")"
PF2="$(w pane split "$PF" right --focus)"
sleep 1
eq "pane split --focus focuses the new pane" "$(focus_of)" "$PF2"
app_post "/focus?pane=$PF2" >/dev/null
app_post "/panemenu?action=run&pane=$PF2&item=split-right" >/dev/null
sleep 1
eq "the app's Split focuses the new pane" "$(st --arg p "$PF2" '.focus_key != $p')" "true"

# A space in a window closes with its last pane too.
P4="$(pane_of "$S1")"
w pane start "$P4" terminal >/dev/null
w pane close "$P4" >/dev/null
check "a space in a window closes with its last pane" poll 10 gone "$S1"

finish
