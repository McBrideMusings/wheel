#!/usr/bin/env bash
# § 4 A pane header's Change Type ▸ submenu (wheel-36et): Shell, each found agent, Browser and
# Empty, without the pane's own kind, run through `POST /panemenu?action=run&pane=&item=`, the call the menu's buttons make, and
# read back from `.panes[p].menu` and `.panes[p].kind` in /state and `wheel space ls`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/alpha"
S="$(w space new --dir "$SCR/alpha")"
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.window_info.windows.windows[0].spaces | length == 1)' 20
P="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | first')"
kinds() { st --arg p "$P" '[.panes[$p].menu[] | select(.id == "kind") | .children[].id | select((startswith("kind:agent:") | not) or . == "kind:agent:claude")] | join(",")'; }
kind_of() { st --arg p "$P" '.panes[$p].kind'; }
pick() { app_post "/panemenu?action=run&pane=$P&item=$1" >/dev/null; }
status() { curl -s -o /dev/null -w '%{http_code}' -X POST -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT/panemenu?action=run&pane=$P&item=$1"; }
wait_kind() { wait_st ".panes[\"$P\"].kind == \"$1\"" "${2:-10}"; }

eq "an empty pane's Change Type lists the other kinds in order" "$(kinds)" "kind:shell,kind:agent:claude,kind:browser"

pick kind:shell
wait_kind terminal
eq "Shell makes the pane a terminal" "$(kind_of)" "terminal"
eq "a shell's Change Type leaves Shell out" "$(kinds)" "kind:agent:claude,kind:browser,kind:empty"

app_post "/term/type?pane=$P&text=sleep%20600%0D" >/dev/null
sleep 1
pick kind:agent:claude
wait_st '.confirmation != null' 10
eq "Claude Code on a running shell asks first" "$(st .confirmation.title)" "Kill this pane's shell?"
app_post "/confirm?answer=yes" >/dev/null
wait_kind agent 15
eq "Claude Code makes the pane an agent" "$(kind_of)" "agent"
eq "the shell's terminal is released" "$(w status --json | jq '[.terminals[]? | select(.alive)] | length')" "0"

pick kind:browser
wait_st '.confirmation != null' 10
eq "Browser on an agent asks first" "$(st .confirmation.title)" "End this pane's agent?"
app_post "/confirm?answer=yes" >/dev/null
wait_kind browser
eq "Browser makes the pane a browser" "$(kind_of)" "browser"

pick kind:empty
wait_kind empty
eq "Empty makes the pane empty (a browser asks nothing)" "$(kind_of)" "empty"

eq "the pane's own kind is refused with 409" "$(status kind:empty)" "409"
eq "Split ▸ opens its submenu" "$(status split)" "200"
eq "the submenu shows" "$(st .pane_menu.sub)" "split"
finish
