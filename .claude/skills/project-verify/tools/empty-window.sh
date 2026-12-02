#!/usr/bin/env bash
# § 6 A window with no spaces: a window switched, through the host pill's switcher, to a session that holds none lists no spaces, and a
# space picked in its command palette is shown in that window (it takes the space's session) while the
# window the space was in keeps showing it. With WHEEL_SHOTS set it saves the empty window.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 2))
S1=${IDS[0]}
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.[0].spaces | length == 2)' 20
A="$(win_ids | head -1)"
win_spaces() { st -c --arg w "$1" '[.window_info.windows.windows[] | select(.id == $w) | .spaces[].id]'; }

# An empty window: a new window switched to a session with no spaces.
NS="$(w session new Empty)"
B="$(w window new)"
check "a new window opened" test -n "$B"
check "it lists in the app's windows" wait_st ".window_info.windows.windows | map(.id) | index(\"$B\") != null" 10
app_post "/title?id=host&window=$B" >/dev/null
app_post "/titlemenu?action=select&item=session:local:$NS&window=$B" >/dev/null
check "the window shows the empty session" wait_st ".window_info.windows.windows[] | select(.id == \"$B\") | .session == \"$NS\"" 10
eq "the empty window lists no spaces" "$(win_spaces "$B")" "[]"
if [ -n "${WHEEL_SHOTS:-}" ]; then mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?window=$B&path=$WHEEL_SHOTS/empty-window.png" >/dev/null && echo "     shot $WHEEL_SHOTS/empty-window.png"; fi

app_post "/palette?action=open&window=$B" >/dev/null
app_post "/palette?action=type&text=proj1&window=$B" >/dev/null
ROW="$(app_get "/state?window=$B" | jq -r --arg s "$S1" '[.palette.rows[]] | index("space:" + $s)')"
check "the palette lists the space from the other window" test "$ROW" != "null"
app_post "/palette?action=select&index=$ROW&window=$B" >/dev/null
app_post "/palette?action=run&window=$B" >/dev/null
check "the picked space is shown in the empty window" wait_st ".window_info.windows.windows[] | select(.id == \"$B\") | .active == \"$S1\"" 5
eq "the empty window now lists the space among its spaces" "$(win_spaces "$B" | jq -r --arg s "$S1" 'index($s) != null')" "true"
eq "the window the space was in still shows it" "$(st --arg w "$A" '.window_info.windows.windows[] | select(.id == $w) | .active')" "$S1"

finish
