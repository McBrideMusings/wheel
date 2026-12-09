#!/usr/bin/env bash
# An empty pane's folder line (wheel-wiunh.4): the pane shows the folder it will open in, pressing
# the line opens the folder picker for that pane, and choosing a folder changes the line. Reads
# `.panes[].picker.dir` in /state; WHEEL_SHOTS=<dir> keeps the window snapshots of each state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

FAKEHOME="$SCR/home"
mkdir -p "$FAKEHOME/Work/x" "$FAKEHOME/Downloads"
git -C "$FAKEHOME/Work/x" init -q
use_fake_agent
HOME="$FAKEHOME" start_daemon --state-file "$SCR/spaces.json"
SP="$(w space new --dir "$FAKEHOME/Work/x")"
P="$(w space ls | jq -r '.spaces[-1].root.id')"
launch_app
wait_st '.window_info.windows.windows | length == 1' 20
wait_st '.panes["'"$P"'"].picker != null' 10
shot() { app_post "/window/snapshot?path=$SHOTS/empty-pane-$1.png" >/dev/null && echo "     shot $SHOTS/empty-pane-$1.png"; }

eq "an empty pane's line names the folder it was made in" "$(st -r '.panes["'"$P"'"].picker.dir')" "$FAKEHOME/Work/x"
shot project

w pane split "$P" right >/dev/null
Q="$(w space ls | jq -r '.spaces[-1] | [.. | objects | select(.kind? == "empty") | .id] | map(select(. != "'"$P"'"))[0]')"
wait_st '.panes["'"$Q"'"].picker != null' 10
eq "a split's empty pane starts in the same folder" "$(st -r '.panes["'"$Q"'"].picker.dir')" "$FAKEHOME/Work/x"

w pane set-dir "$Q" "$FAKEHOME/Downloads" >/dev/null 2>&1 || true
app_post "/picker/folder?pane=$P" >/dev/null
wait_st '.palette.open == true' 5
eq "pressing the line opens the folder picker" "$(st .palette.mode)" "new_space"
shot picker-open
app_post "/palette?action=type&text=$FAKEHOME/Downloads" >/dev/null
sleep 0.6
app_post "/key?keys=cmd%2Benter" >/dev/null
wait_st '.panes["'"$P"'"].picker.dir == "'"$FAKEHOME/Downloads"'"' 10
eq "choosing a folder changes the line" "$(st -r '.panes["'"$P"'"].picker.dir')" "$FAKEHOME/Downloads"
eq "and wheeld holds it on the pane" "$(w space ls | jq -r '.. | objects | select(.id? == "'"$P"'") | .cwd')" "$FAKEHOME/Downloads"
shot changed
finish
