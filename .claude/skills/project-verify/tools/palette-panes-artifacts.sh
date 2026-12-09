#!/usr/bin/env bash
# § The command palette's pane and artifact rows (wheel-6d7g): the palette lists the panes of every
# space and the active space's artifacts; running a pane row focuses that pane (in its own space),
# running an artifact row adds a web pane right of the focused pane. The rows are read from /state as
# ids (`pane:<id>`, `artifact:project/<name>`). Drives the GPUI Mac app through its debug server
# against this script's own daemon.
# WHEEL_SHOTS=<dir> keeps the window snapshots.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
LOOK=gpui

start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/one" "$SCR/two"
w space new --dir "$SCR/one" >/dev/null
w space new --dir "$SCR/two" >/dev/null
S1="$(w space ls | jget spaces.0.id)"
S2="$(w space ls | jget spaces.1.id)"
w artifact new status --space "$S2" >/dev/null
printf '<!doctype html><title>status</title><p>palette-artifact</p>' >"$SCR/two/.wheel/artifacts/status/index.html" 2>/dev/null
P1="$(w space ls | jq -r --arg s "$S1" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | first')"; w pane split "$P1" right >/dev/null
launch_app
wait_st '.window_info.windows.windows | length == 1' 20
wait_st '.spaces | length >= 2' 20
app_post "/focus?space=$S2" >/dev/null

palette() { app_post "/palette?$1" >/dev/null; }
settle() { sleep 0.6; }
shot() { app_post "/window/snapshot?path=$SHOTS/palette-$1-$LOOK.png" >/dev/null && echo "     shot $SHOTS/palette-$1-$LOOK.png"; }
focused() { st '.focus_key'; }

palette "action=open&mode=root"
palette "action=type&text=go%20to"
check "the palette lists a pane row" wait_st '[.palette.rows[] | select(startswith("pane:"))] | length >= 2' 10
shot panes
palette "action=type&text=status"
check "the palette lists the status artifact" wait_st '[.palette.rows[] | select(. == "artifact:project/status")] | length == 1' 10
st -c '.palette.rows'
eq "typing status leaves the artifact row" "$(st -c '[.palette.rows[] | select(startswith("artifact:"))]')" '["artifact:project/status"]'
shot artifact

# Running a pane row of another space focuses it.
TARGET="$(w space ls | jq -r --arg s "$S1" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | last')"
palette "action=type&text=go%20to"
settle
IDX="$(st --arg t "pane:$TARGET" '.palette.rows | index($t)')"
palette "action=select&index=$IDX"
palette "action=run"
check "running a pane row closes the palette" wait_st '.palette.open == false' 5
settle
eq "the pane is the focused pane of its space" "$(focused)" "$TARGET"

# Running the artifact row splits right of the focused pane and shows it. A click on the
# space's row switches to it (the row is hit only while the sidebar shows), and the keyboard
# goes with it to a pane of that space.
app_post "/sidebar?open=true&quiet=1" >/dev/null
app_post "/spacetap?space=$S2" >/dev/null
check "a click on the other space's row shows it" wait_st --arg s "$S2" '.active == $s' 5
S2PANES="$(w space ls | jq -c --arg s "$S2" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id]')"
check "the keyboard moves to a pane of the space shown" wait_st --argjson p "$S2PANES" '.focus_key as $f | $p | index($f) != null' 5
BEFORE="$(w space ls | jq --arg s "$S2" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.kind? == "web")] | length')"
palette "action=open&mode=root"
palette "action=type&text=status"
settle
palette "action=run"
webs() { [ "$(w space ls | jq --arg s "$S2" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.kind? == "web")] | length')" -gt "$BEFORE" ]; }
check "the space gained a web pane" poll 10 webs
NEWWEB="$(w space ls | jq -r --arg s "$S2" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.kind? == "web") | .id] | last')"
check "the palette's artifact row focuses the new web pane" wait_st ".focus_key == \"$NEWWEB\"" 5
shot after

finish
