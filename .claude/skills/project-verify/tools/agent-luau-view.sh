#!/usr/bin/env bash
# The agent view as a Luau pane (daemon/plugins/agent, wheel-xy1y.6.5): an agent pane switched to
# its Luau view in the hidden Mac app, against this script's own daemon and the fake agent. The
# view binds ui.state, so it runs once (perf.renders stays 1) while a message, a streamed reply, a
# permission request and the composer change what it draws.
# Cases: 1 the empty transcript row; 2 a message sent from the CLI and its echo; 3 a reply drawn
# while it streams and whole once the turn ends; 4 a permission request draws the host's card above
# the view and the tool card reads "Waiting for permission"; 5 the composer's field and Send send a
# message; every case with renders 1. WHEEL_SHOTS=<dir> keeps the window snapshots. AGENT_VIEW_FROM=<package dir>
# runs that copy of the package (as a project plugin, which wins over the built-in), for a before shot.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
APP="${WHEEL_MAC_APP:-$REPO/clients/gpui/target/app/Wheel Dev.app}"
WHEEL_MAC_APP="$APP"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
if [ -n "${AGENT_VIEW_FROM:-}" ]; then mkdir -p "$SCR/a/.wheel/plugins" && cp -R "$AGENT_VIEW_FROM" "$SCR/a/.wheel/plugins/agent"; fi
A="$(w space new --dir "$SCR/a")"
launch_app
wait_st --arg s "$A" '.active == $s' 20
P="$(st --arg s "$A" '.spaces[] | select(.id==$s) | .panes[0]')"
w pane start "$P" agent >/dev/null
wait_st --arg p "$P" '.panes[$p].kind == "agent"' 15

app_post "/panemenu?action=run&pane=$P&item=agent-view" >/dev/null
wait_st --arg p "$P" '.panes[$p].agent_view == "luau"' 10
eq "the pane shows its Luau view" "$(st --arg p "$P" '.panes[$p].agent_view')" luau

plug() { app_post "/plugin?pane=$P&action=state" | jq -r "$@"; }
texts() { plug '[.components[] | .text // empty] | join("\n")'; }
has_text() { texts | grep -qF -- "$1"; }
renders() { plug '.perf.renders'; }

poll 15 has_text "Give this agent a task." && ok "1 an empty transcript draws its one row" || fail "1 the empty row" "$(texts | head -20)"
eq "1 the view ran once" "$(renders)" 1

w agent send "$P" "hello luau" >/dev/null
poll 15 has_text "echo: hello luau" && ok "2 a message and its echo are drawn" || fail "2 the echo" "$(texts | tail -20)"
eq "2 the view still ran once" "$(renders)" 1
app_post "/window/snapshot?path=$SHOTS/agent-luau-echo.png" >/dev/null

bg w agent send "$P" "work gaps" >/dev/null
poll 15 has_text "The tests pass." && ok "3 the reply draws while it streams" || fail "3 the streamed part" "$(texts | tail -20)"
mid="$(texts)"
case "$mid" in *"needs changing."*) fail "3 the reply was whole at the first look; nothing streamed" ;; *) ok "3 the first look held only part of the reply" ;; esac
poll 20 has_text "Nothing else needs changing." && ok "3 the whole reply is drawn once the turn ends" || fail "3 the whole reply" "$(texts | tail -20)"
eq "3 the view still ran once" "$(renders)" 1

bg w agent send "$P" "permission please" >/dev/null
wait_st --arg p "$P" '.panes[$p].perm_card != null' 15
check "4 the host draws the permission card" test "$(st --arg p "$P" '.panes[$p].perm_card != null')" = true
poll 10 has_text "Waiting for permission" && ok "4 the tool card waits for permission" || fail "4 Waiting for permission" "$(texts | tail -20)"
eq "4 the pane still shows its Luau view" "$(st --arg p "$P" '.panes[$p].agent_view')" luau
app_post "/window/snapshot?path=$SHOTS/agent-luau-permission.png" >/dev/null
w perm answer "$P" allow >/dev/null
wait_st --arg p "$P" '.panes[$p].perm_card == null' 15
poll 15 has_text "permission: allow" && ok "4 the answer reaches the agent and its reply draws" || fail "4 the answer" "$(texts | tail -20)"
eq "4 the view still ran once" "$(renders)" 1

FIELD="$(plug '[.components[] | select(.type == "TextField")][0].id')"
SEND="$(plug '[.components[] | select(.type == "Button")][0].id')"
app_post "/plugin?pane=$P&action=set&component=$FIELD&value=from%20the%20field" >/dev/null
app_post "/plugin?pane=$P&action=press&component=$SEND" >/dev/null
poll 15 has_text "echo: from the field" && ok "5 the composer sends what the field holds" || fail "5 the composer ($FIELD, $SEND)" "$(plug '.components' | tail -20)"
eq "5 Send clears the field" "$(plug --arg f "$FIELD" '.components[] | select(.id == $f) | .value')" ""
eq "5 the view still ran once" "$(renders)" 1
app_post "/window/snapshot?path=$SHOTS/agent-luau-composer.png" >/dev/null
echo "shots: $SHOTS"
finish
