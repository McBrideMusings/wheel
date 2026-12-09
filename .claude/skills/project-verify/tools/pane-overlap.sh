#!/usr/bin/env bash
# § Four chat panes side by side in one window never draw over each other. The check reads each
# pane's drawn frame from /state ([x, y, w, h]) and requires neighbouring frames not to intersect,
# then draws the window to $WHEEL_SHOTS/pane-overlap.png.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS" "$SCR/a"
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE_AGENT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

A="$(w space new --dir "$SCR/a")"
sp() { w space ls | jq -r --arg s "$A" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node? == "pane") | .id] | .[]'; }
while [ "$(sp | wc -l)" -lt 4 ]; do
  w pane split "$(sp | tail -1)" right >/dev/null
done
for p in $(sp); do w pane start "$p" agent >/dev/null; done

launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 20
app_post "/focus?space=$A" >/dev/null
check "four agent panes are drawn" wait_st '[.panes[] | select(.kind == "agent")] | length == 4' 20
sleep 2

# Every pair of drawn frames: the overlap along x must be zero (side by side, so x decides).
OVER="$(st '[.panes[] | select(.kind == "agent" and .frame != null) | .frame] | sort_by(.[0]) as $f
  | [range(0; ($f | length) - 1) | ($f[.][0] + $f[.][2]) - $f[. + 1][0]] | map(select(. > 0.5)) | length')"
eq "no two panes' frames overlap" "$OVER" "0"
eq "all four frames are drawn" "$(st '[.panes[] | select(.kind == "agent" and .frame != null)] | length')" "4"
app_post "/window/snapshot?path=$SHOTS/pane-overlap.png" >/dev/null && echo "shot $SHOTS/pane-overlap.png"
finish
