#!/usr/bin/env bash
# § 7 Status dots: the Mac app (the GPUI client) takes the status the daemon sends for each pane and
# space (`.panes[p].status` for the shown space's panes, `.spaces[].status`), puts each agent's
# dot on its session row (`.sidebar.rows[].pane_rows[]` `status`, `dot`), and `status.dots` hides
# ranks. Drives the real Mac app through its debug server against this script's own daemon. Window
# shots go to $WHEEL_SHOTS (default: $SCR/shots), one per sidebar state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
unset WHEEL_PANE # a script run from a Wheel pane would resolve every `wheel config` against that pane's space

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"

# Space A holds two agent panes (one waiting on a permission, one with a turn running), B an agent
# whose turn ended unseen (done), D a pane that runs no agent.
mkdir -p "$SCR/a" "$SCR/b" "$SCR/d"
A="$(w space new "$SCR/a")"; B="$(w space new "$SCR/b")"; D="$(w space new "$SCR/d")"
pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
PA1="$(pane_of "$A")"
w pane split "$PA1" right >/dev/null
PA2="$(w space ls | jq -r --arg s "$A" --arg p "$PA1" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node=="pane") | .id | select(. != $p)] | first')"
PB="$(pane_of "$B")"; PD="$(pane_of "$D")"
w pane start "$PA1" agent >/dev/null
w pane start "$PA2" agent >/dev/null
w pane start "$PB" agent --message "hello" >/dev/null
w pane start "$PD" terminal >/dev/null
bg w agent send "$PA1" "permission please"
bg w agent send "$PA2" "work slowly 600"

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
wait_pane() { wait_st ".panes[\"$1\"].status.kind == \"$2\"" "${3:-20}"; }
wait_space() { wait_st ".spaces[] | select(.id == \"$1\") | .status.kind == \"$2\"" "${3:-20}"; }
# dots <space>: the status marks the space's session rows draw, as a sorted list of ranks.
dots() { st --arg s "$1" -c '[.sidebar.rows[] | select(.id == $s) | .pane_rows[] | select(.dot) | .status] | sort'; }
check "the waiting pane is needs_you with 1 waiting" wait_st ".panes[\"$PA1\"].status | .kind == \"needs_you\" and .waiting == 1" 20
check "the running pane is working" wait_pane "$PA2" working
check "the idle pane's space shows done (a turn ended unseen)" wait_space "$B" done
eq "a space with no agent pane has no status" "$(st --arg s "$D" '.spaces[] | select(.id==$s) | .status')" "null"
eq "space A takes the highest rank" "$(st --arg s "$A" '.spaces[] | select(.id==$s) | .status.kind')" "needs_you"
eq "space A's session rows draw a dot per agent" "$(dots "$A")" '["needs_you","working"]'
eq "space B's session row draws its done dot" "$(dots "$B")" '["done"]'
eq "space D's session rows draw none" "$(dots "$D")" '[]'

shoot() { # shoot <name>: the current window's drawing
  wait_space "$B" done
  app_post "/focus?space=$A" >/dev/null
  sleep 1
  app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null
  echo "shot $SHOTS/$1.png"
}

app_post "/sidebar?open=true" >/dev/null
shoot sidebar-open
app_post "/sidebar?open=false" >/dev/null
shoot sidebar-closed
app_post "/sidebar?open=true" >/dev/null

# Answering the request takes the pane out of needs_you.
PERM="$(perm_id)"
w perm answer "$PERM" allow >/dev/null
check "answering the request takes the pane out of needs_you" wait_st ".panes[\"$PA1\"].status.kind != \"needs_you\"" 20
check "space A is working while its other agent runs" wait_space "$A" working

# status.dots hides ranks.
w config set status.dots needs_you,done --machine >/dev/null
check "status.dots reaches the app (the working rank stops drawing)" wait_st "[.sidebar.rows[] | select(.id == \"$A\") | .pane_rows[] | .status] | index(\"working\") == null" 10
eq "a working agent keeps its status but its dot is not drawn" "$(st --arg p "$PA2" '.panes[$p].status.kind')" "working"
eq "a done agent is drawn" "$(dots "$B")" '["done"]'
w config set status.dots "" --machine >/dev/null
check "an empty status.dots draws nothing" wait_st "[.sidebar.rows[] | .pane_rows[] | select(.dot)] | length == 0" 10
sleep 1
app_post "/window/snapshot?path=$SHOTS/none-drawn.png" >/dev/null
w config unset status.dots --machine >/dev/null
check "unsetting it draws every rank again" wait_st "[.sidebar.rows[] | select(.id == \"$A\") | .pane_rows[] | .status] | index(\"working\") != null" 10
finish
