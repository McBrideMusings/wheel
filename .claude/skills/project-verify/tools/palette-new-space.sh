#!/usr/bin/env bash
# § New Space mode of the command palette (wheel-a10q.2): open with mode=new_space, name and path
# queries, tab, a missing path, running an open folder and a closed one. The palette's rows are read
# from /state as row ids (`folder:<path>`, `missing:<path>`). Drives the GPUI
# Mac app through its debug server against this script's own daemon, whose home directory is a fixture.
# WHEEL_SHOTS=<dir> keeps the window snapshots.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

FAKEHOME="$SCR/home"
mkdir -p "$FAKEHOME/Projects/wheel" "$FAKEHOME/Projects/wharf" "$FAKEHOME/Projects/notes"
use_fake_agent
HOME="$FAKEHOME" start_daemon --state-file "$SCR/spaces.json"
w config set --machine spaces.roots "~/Projects" >/dev/null
launch_app
wait_st '.window_info.windows.windows | length == 1' 20

shot() { app_post "/window/snapshot?path=$SHOTS/new-space-$1.png" >/dev/null && echo "     shot $SHOTS/new-space-$1.png"; }
rows() { st -c '.palette.rows'; }
palette() { app_post "/palette?$1" >/dev/null; }
settle() { sleep 0.6; }

palette "action=open&mode=new_space"
settle
eq "the palette opens in new_space mode" "$(st .palette.mode)" "new_space"
eq "an empty field lists the root and its folders" "$(rows)" \
  "[\"folder:$FAKEHOME/Projects\",\"folder:$FAKEHOME/Projects/notes\",\"folder:$FAKEHOME/Projects/wharf\",\"folder:$FAKEHOME/Projects/wheel\"]"
eq "the local picker has the Finder action" "$(st '.palette.choose_in_finder')" "true"
shot empty

palette "action=type&text=whe"
settle
eq "a name with no path finds the folder under the root, by its absolute path" "$(rows)" "[\"folder:$FAKEHOME/Projects/wheel\"]"
shot name

palette "action=type&text=~/Projects/wh"
settle
eq "a path query lists that folder's subfolders matching the rest" "$(rows)" "[\"folder:$FAKEHOME/Projects/wharf\",\"folder:$FAKEHOME/Projects/wheel\",\"folder:~/Projects/wh\"]"
shot path
palette "action=select&index=1"
app_post "/key?keys=tab" >/dev/null
settle
eq "tab completes the query with the way it was typed" "$(st .palette.query)" "~/Projects/wheel/"

# An open folder is still listed, and running it shows that space.
SP="$(w space new --dir "$FAKEHOME/Projects/wharf")"
wait_st '.spaces | length >= 1' 10
palette "action=type&text=~/Projects/wha"
settle
eq "an open folder is still listed" "$(st '.palette.rows[0]')" "folder:$FAKEHOME/Projects/wharf"
BEFORE="$(w space ls | jq '.spaces | length')"
palette "action=run"
wait_st '.palette.folder_to_open != null' 5
app_post "/key?keys=cmd%2Benter" >/dev/null
settle
eq "running an open folder opens no second space" "$(w space ls | jq '.spaces | length')" "$BEFORE"
eq "and closes the palette" "$(st .palette.open)" "false"
eq "and shows that space" "$(st -r .window_info.windows.windows[0].active)" "$SP"

# A missing path.
palette "action=open&mode=new_space"
palette "action=type&text=~/Projcts/"
settle
eq "a missing path says so" "$(rows)" '["missing:~/Projcts/"]'
shot missing

# Running a folder that is not open makes its space.
palette "action=type&text=~/Projects/wheel"
settle
app_post "/key?keys=cmd%2Benter" >/dev/null
wait_st '.palette.open == false' 5
settle
eq "running a closed folder creates a space for it" "$(w space ls | jq -r '[.spaces[].cwd] | map(select(endswith("/Projects/wheel"))) | length')" "1"
NEWSP="$(w space ls | jq -r '[.spaces[] | select(.cwd | endswith("/Projects/wheel")) | .id][0]')"
eq "and the focused window shows that new space" "$(st '[.window_info.windows.windows[] | select(.focused)][0].active')" "$NEWSP"

finish
