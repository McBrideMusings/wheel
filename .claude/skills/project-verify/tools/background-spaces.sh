#!/usr/bin/env bash
# Four steps fail against the GPUI app until wheel-9yu6.14 and wheel-9yu6.15 are fixed.
# § 4 Background spaces (ADR-0014): `wheel space new --background` makes a space that runs with no
# window and leaves the screen alone; the Mac app closes a background space once its last pane
# closes, and nothing else. Nothing but an explicit focus shows a space or focuses a pane, and a
# space in a window keeps one empty pane when its last pane closes. Drives the real Mac app
# through its debug server against this script's own daemon.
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
bg_has() { st --arg s "$1" '[.window_info.windows.background[].id] | index($s) != null'; }
shown() { st '.window_info.windows.windows[0].active'; }
focus_of() { st '.focus_key'; }

# A background space: in no window, and the screen still shows what it showed.
B="$(w space new "$SCR/proj1" --name "proj1 swarm" --background)"
sleep 1
eq "the new space is a background space" "$(bg_has "$B")" "true"
eq "the window still holds only the first space" "$(win_spaces)" "[\"$S1\"]"
eq "the window still shows the first space" "$(shown)" "$S1"
has_log "space created.*background=false" "the daemon logs the space made"

# Its one empty pane is not a closed last pane.
sleep 2
eq "a fresh background space with one empty pane stays" "$(gone "$B" && echo gone || echo kept)" "kept"

# Two panes, close one: still there. Close the last: the app closes the space.
P1="$(pane_of "$B")"
w pane start "$P1" terminal >/dev/null
P2="$(w pane split "$P1" right)"
sleep 1
eq "a background split leaves the space in the background" "$(bg_has "$B")" "true"
w pane close "$P2" >/dev/null
sleep 1
eq "closing one of two panes keeps the background space" "$(gone "$B" && echo gone || echo kept)" "kept"
w pane close "$P1" >/dev/null
check "closing its last pane closes the background space" poll 10 gone "$B"

# A background space whose one pane only became empty keeps it.
B2="$(w space new "$SCR/proj1" --name "kind check" --background)"
sleep 1
P3="$(pane_of "$B2")"
w pane start "$P3" terminal >/dev/null
w pane kind "$P3" empty >/dev/null
sleep 2
eq "a background space whose pane became empty stays" "$(gone "$B2" && echo gone || echo kept)" "kept"

# Nothing but an explicit focus shows a space or focuses a pane (ADR-0014).
T="$(w space new "$SCR/proj1" --name "tab check")"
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
F="$(w space new "$SCR/proj1" --name "focus check" --focus)"
check "space new --focus shows the new space" wait_st ".window_info.windows.windows[0].active == \"$F\"" 10
PF="$(pane_of "$F")"
PF2="$(w pane split "$PF" right --focus)"
sleep 1
eq "pane split --focus focuses the new pane" "$(focus_of)" "$PF2"
app_post "/focus?pane=$PF2" >/dev/null
app_post "/panemenu?action=run&pane=$PF2&item=split-right" >/dev/null
sleep 1
eq "the app's Split focuses the new pane" "$(st --arg p "$PF2" '.focus_key != $p')" "true"

# A space in a window keeps one empty pane when its last pane closes.
P4="$(pane_of "$S1")"
w pane start "$P4" terminal >/dev/null
w pane close "$P4" >/dev/null
sleep 2
eq "a space in a window survives its last pane closing" "$(gone "$S1" && echo gone || echo kept)" "kept"
eq "and holds one new empty pane" "$(w space ls | jq -r --arg s "$S1" '.spaces[] | select(.id == $s) | .root.kind')" "empty"

finish
