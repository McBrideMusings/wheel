#!/usr/bin/env bash
# § Performance: a terminal that prints draws no agent body. One space, an agent pane of REPLIES
# replies (default 40) beside a terminal printing a line every 50 ms, no turn running; records
# SECS s (default 10) with POST /metrics. The terminal's output redraws the window each frame and
# the agent pane's body not at all (limit 3 draws; each printed line used to draw it again).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
REPLIES="${REPLIES:-40}"; SECS="${SECS:-10}"
MSG='## Reply N

Prose with `inline code` and **bold** text long enough to wrap across lines in a narrow pane.'
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
A="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
T="$(w pane split "$A" right)"; w pane kind "$T" terminal >/dev/null
w pane start "$A" agent >/dev/null
for i in $(seq 1 "$REPLIES"); do w agent send "$A" "${MSG//N/$i}" >/dev/null; done
w pane run "$T" 'while true; do date; sleep 0.05; done' >/dev/null 2>&1
launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 30
app_post "/window/size?w=1400&h=900" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 8
app_post "/metrics?action=start" >/dev/null; sleep "$SECS"; R="$(app_post "/metrics?action=stop")"
FRAMES="$(jq -r .frames <<<"$R")"; DRAWS="$(jq -r --arg p "$A" '[.bodies[$p], .conversations[$p] | . // 0] | max' <<<"$R")"
echo "perf terminal output: $FRAMES frames in $SECS s, the agent body drew $DRAWS times"
check "the terminal's output draws frames ($FRAMES)" test "$FRAMES" -gt 20
check "the agent pane's body draws at most 3 times while the terminal prints ($DRAWS)" test "$DRAWS" -le 3
finish
