#!/usr/bin/env bash
# § 4 A space's context menu (its tab and sidebar row) and `wheel space focus` on a space no window
# shows, in the GPUI Mac app. `POST /spacemenu?space=` opens the menu and `.sidebar.menu.items` lists
# it; with `&item=` it runs that item, the call the menu's buttons make. Results are read back from
# `.window_info.windows` in /state and the CLI.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 4))
S1=${IDS[0]} S2=${IDS[1]} S3=${IDS[2]} S4=${IDS[3]}
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.window_info.windows.windows[0].spaces | length == 4)' 20
A="$(st '.window_info.windows.windows[0].id')"
order() { st --arg w "$1" '.window_info.windows.windows[] | select(.id==$w) | .spaces | map(.id) | join(",")'; }
menu() { app_post "/spacemenu?space=$1&item=$2" >/dev/null; }
open_menu() { app_post "/spacemenu?space=$1" >/dev/null; }
item() { st --arg s "$1" --arg i "$2" ".sidebar.menu | select(.space == \$s) | .items[] | select(.id==\$i) | $3"; }

# What the menu lists, in order, and what is off.
open_menu "$S1"
eq "the menu lists its items in order" "$(st --arg s "$S1" '.sidebar.menu | select(.space == $s) | [.items[].id] | join(",")')" \
  "rename,new-pane,move,little,close-others,close"
eq "Move to Session lists New Session" "$(st --arg s "$S1" '.sidebar.menu | select(.space == $s) | [.items[] | select(.id=="move") | .children[].id] | join(",")')" "new-session"
eq "both close items are destructive" "$(st --arg s "$S1" '.sidebar.menu | select(.space == $s) | [.items[] | select(.destructive) | .id] | join(",")')" "close-others,close"
menu "$S1" move
eq "Move to Session opens its submenu" "$(st .space_menu.sub)" "move"

# Reorder without a mouse, from the tab's menu; the window keeps showing what it showed.
app_post "/spacetap?space=$S4" >/dev/null
wait_st ".active == \"$S4\"" 5
SHOWN="$(st --arg w "$A" '.window_info.windows.windows[] | select(.id==$w) | .active')"
menu "tab:$S1" right
check "Move Right swaps it with the next space" wait_st ".window_info.windows.windows[0].spaces | map(.id) | join(\",\") == \"$S2,$S1,$S3,$S4\"" 5
eq "a reorder leaves the window showing the same space" "$(st --arg w "$A" '.window_info.windows.windows[] | select(.id==$w) | .active')" "$SHOWN"
menu "tab:$S1" left
check "Move Left puts it back" wait_st ".window_info.windows.windows[0].spaces | map(.id) | join(\",\") == \"$S1,$S2,$S3,$S4\"" 5
menu "tab:$S1" left
sleep 0.5
eq "Move Left on the first space changes nothing" "$(order "$A")" "$S1,$S2,$S3,$S4"

# New Pane adds one empty pane to the space.
before="$(w space ls | jq --arg s "$S2" '[.spaces[] | select(.id==$s) | .. | objects | select(.node=="pane")] | length')"
menu "$S2" new-pane
sleep 1
eq "New Pane adds one pane" "$(w space ls | jq --arg s "$S2" '[.spaces[] | select(.id==$s) | .. | objects | select(.node=="pane")] | length')" "$((before + 1))"

# Placement: a new session. A hidden app opens no window for it, so the session's spaces are the
# background spaces; the menu then lists that session to move to.
menu "$S4" new-session
check "Move to New Session takes it out of the window" wait_st ".window_info.windows.background | map(.id) | index(\"$S4\") != null" 5
eq "the first window keeps the others" "$(order "$A")" "$S1,$S2,$S3"
SESS_B="$(st --arg s "$S4" '[.sessions[] | select(.spaces | index($s))][0].id')"
echo "     new session: $SESS_B"
open_menu "$S1"
eq "the first window's menu lists the other session under Move to Session" "$(st --arg s "$S1" --arg b "session:$SESS_B" '.sidebar.menu | select(.space == $s) | [.items[] | select(.id=="move") | .children[] | select(.id==$b)] | length')" "1"
menu "$S3" "session:$SESS_B"
check "Move to a session sends the space there" wait_st ".window_info.windows.background | map(.id) | index(\"$S3\") != null" 5
eq "the first window lists what is left" "$(order "$A")" "$S1,$S2"

# A space no window shows stays in the background until wheeld makes it active (from another active
# space, so it is news); the little windows then say what they hold.
w space focus "$S1" >/dev/null
sleep 1
w space focus "$S3" >/dev/null
sleep 1
echo "     little: $(st -c '.window_info.little') background: $(st -c '.window_info.windows.background')"
eq "space focus opens a space no window shows in a little window that belongs to no window" "$(st --arg s "$S3" '[.window_info.little.littles[] | select(.space == $s and .owner == null)] | length')" "1"
eq "the first window's spaces are unchanged" "$(order "$A")" "$S1,$S2"

# Close Other Spaces asks first when something runs there, then closes the rest of the window.
P2="$(w space ls | jq -r --arg s "$S2" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node=="pane")][0].id')"
w pane start "$P2" terminal >/dev/null
sleep 1
w term send "$P2" 'sleep 600' --enter >/dev/null
sleep 1
menu "$S1" close-others
eq "Close Other Spaces asks first" "$(st -r '.confirmation.title // empty')" "Did you mean to close 1 other space in this window?"
app_post "/confirm?answer=no" >/dev/null
eq "declining closes nothing" "$(order "$A")" "$S1,$S2"
menu "$S1" close-others
app_post "/confirm?answer=yes" >/dev/null
check "accepting closes the other space" wait_st "[.spaces[].id] | index(\"$S2\") == null" 5
eq "the kept space is still in its window" "$(order "$A")" "$S1"

finish
