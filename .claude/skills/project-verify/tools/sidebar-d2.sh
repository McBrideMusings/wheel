#!/usr/bin/env bash
# § 4 The optional sidebar (D2): 280 pt, closed at launch. Shown, it holds the toggle, the eye, ⌘ and +
# in its top row (the title row draws none of them), a host group with a label per space and a 34 pt
# row per pane (a 20 pt tile and a status dot), and settings, the orchestrator and add host at the
# bottom. Space A holds two agent panes (one waiting on a permission, one working), B an agent whose
# turn ended (done), D a terminal. Shots go to $WHEEL_SHOTS (default $SCR/shots): sidebar-hidden,
# sidebar-shown, sidebar-selected-row, sidebar-row-needs-you.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
unset WHEEL_PANE

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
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
bg() { "$@" >/dev/null 2>&1 & }
bg w agent send "$PA1" "permission please"
bg w agent send "$PA2" "work slowly 600"
# Ten more spaces make 13 spaces and 31 panes (an agent first, then terminals), more rows than the
# window is tall, so the list has to scroll.
for n in $(seq 1 10); do
  mkdir -p "$SCR/m$n"
  M="$(w space new "$SCR/m$n")"
  MP="$(pane_of "$M")"
  w pane start "$MP" agent >/dev/null
  extra=1; [ "$n" -le 3 ] && extra=2
  for _ in $(seq 1 "$extra"); do
    T="$(w pane split "$MP" right)"
    w pane kind "$T" terminal >/dev/null
  done
done

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
app_post "/window/size?w=1400&h=900" >/dev/null
wait_st ".panes[\"$PA1\"].status.kind == \"needs_you\"" 20
wait_st ".panes[\"$PA2\"].status.kind == \"working\"" 20
app_post "/focus?space=$A" >/dev/null
sleep 1
geo() { app_get /geometry; }
shot() { app_post "/window/snapshot?path=$SHOTS/sidebar-$1.png" >/dev/null && echo "     shot $SHOTS/sidebar-$1.png"; }

eq "the window opens with the sidebar closed" "$(st '.sidebar.shown')" "false"
eq "the title row holds the eye, palette and new space" "$(geo | jq -r '[.title_buttons | keys[] | select(startswith("tab-") | not)] | join(",")')" "eye,host,new-space,palette,sidebar"
shot hidden

app_post "/sidebar?open=true" >/dev/null
check "the sidebar shows" wait_st '.sidebar.shown == true' 5
sleep 1
eq "it is 280 pt wide" "$(st '.sidebar.frame[2] | floor')" "280"
eq "case 1: the title row drew the eye, palette and new space out" "$(geo | jq -r '[.title_buttons | keys[] | select(startswith("tab-") | not)] | join(",")')" "host"
eq "case 1: the sidebar's top row holds them, each inside the 40 pt top row" "$(st '.sidebar.top | [.eye, .palette, .new] | map(.[1] + .[3] <= 40 and .[0] + .[2] <= 280) | all')" "true"
eq "one host group" "$(st '.sidebar.hosts | length')" "1"
eq "a label per space" "$(st '.sidebar.rows | length')" "13"
eq "case 2: every session row is 34 pt tall" "$(st -c '[.sidebar.rows[].pane_rows[].frame[3]] | unique')" "[34.0]"
eq "case 2: every tile is 20 pt" "$(st -c '[.sidebar.rows[].pane_rows[].tile] | unique')" "[20.0]"
eq "a session row per pane" "$(st '[.sidebar.rows[].pane_rows[]] | length')" "$(st '[.spaces[].panes[]] | length')"
eq "the waiting pane draws a needs-you dot" "$(st --arg p "$PA1" '[.sidebar.rows[].pane_rows[] | select(.pane==$p)] | .[0] | [.status, .dot] | join(" ")')" "needs_you true"
eq "the working pane draws a working mark" "$(st --arg p "$PA2" '[.sidebar.rows[].pane_rows[] | select(.pane==$p)] | .[0] | [.status, .dot] | join(" ")')" "working true"
eq "the terminal row draws no dot" "$(st --arg p "$PD" '[.sidebar.rows[].pane_rows[] | select(.pane==$p)] | .[0].dot')" "false"
shot shown

app_post "/sidebarpress?pane=$PA2" >/dev/null
check "a press on a session row focuses its pane" wait_st "[.sidebar.rows[].pane_rows[] | select(.selected)] | map(.pane) == [\"$PA2\"]" 5
sleep 1
shot selected-row

app_post "/sidebarpress?pane=$PA1" >/dev/null
check "the waiting pane's row is selected" wait_st "[.sidebar.rows[].pane_rows[] | select(.selected)] | map(.pane) == [\"$PA1\"]" 5
sleep 1
shot row-needs-you

# The list scrolls between the top row and the bottom row; both stay put.
app_post "/sidebar/scroll?y=0" >/dev/null
sleep 0.5
shot scroll-top
eq "the list holds more than its window" "$(st '.sidebar | .content > .list[3]')" "true"
TOP_ROW="$(st -c '.sidebar.top')"
app_post "/sidebar/scroll?y=end" >/dev/null
check "the list scrolled to its end" wait_st '.sidebar | .scroll > 0 and ((.scroll + .list[3] - .content) | fabs) < 1' 5
sleep 0.5
shot scroll-bottom
LAST="$(st -c '.sidebar.rows[-1].pane_rows[-1].frame')"
eq "the last session row ends at the bottom of the list" "$(jq -n --argjson f "$LAST" --argjson l "$(st -c '.sidebar.list')" '($f[1] + $f[3] + 6 - ($l[1] + $l[3])) | fabs < 1')" "true"
eq "the first label scrolled out above the list" "$(st '.sidebar | (.rows[0].frame[1] + .rows[0].frame[3]) <= .list[1]')" "true"
eq "the top row did not move" "$(st -c '.sidebar.top')" "$TOP_ROW"
eq "the window itself did not scroll" "$(geo | jq -c '.viewport')" "[1400.0,900.0]"
app_post "/sidebar/scroll?y=0" >/dev/null

# A pane dragged over a space's session rows lands in that space; over the top row or the bottom
# row, scrolled or not, it lands in none.
away() { app_post "/panedrag?action=hover&target=at:$1,$2" >/dev/null; st '.sidebar.pane_drag.away'; }
app_post "/panedrag?action=start&pane=$PD" >/dev/null
AY="$(st --arg s "$A" '.sidebar.rows[] | select(.id==$s) | .frame[1]')"
eq "a pane over a space's first session row lands in that space" "$(away 20 "$(jq -n "$AY + 40")")" "the end of space $A"
eq "a pane over the top row lands in no space" "$(away 20 20)" "null"
eq "a pane over the bottom row lands in no space" "$(away 20 840)" "null"
app_post "/sidebar/scroll?y=end" >/dev/null
sleep 0.3
LASTID="$(st '.sidebar.rows[-1].id')"
LY="$(st '.sidebar.rows[-1].pane_rows[0].frame[1]')"
eq "scrolled: a pane over the last space's first session row lands in it" "$(away 20 "$(jq -n "$LY + 10")")" "the end of space $LASTID"
eq "scrolled: the top row over the scrolled-out first label takes no pane" "$(away 20 30)" "null"
app_post "/panedrag?action=cancel" >/dev/null
app_post "/sidebar/scroll?y=0" >/dev/null

app_post "/sidebarpress?id=eye" >/dev/null
check "the sidebar's eye shows Agents mode" wait_st '.title.mode == "agents"' 5
app_post "/sidebarpress?id=eye" >/dev/null
check "and shows the spaces again" wait_st '.title.mode == "spaces"' 5
app_post "/sidebarpress?id=palette" >/dev/null
check "the sidebar's ⌘ opens the command palette" wait_st '.palette.open == true' 5
app_post "/key?keys=escape" >/dev/null
app_post "/sidebarpress?id=toggle" >/dev/null
check "the toggle hides the sidebar" wait_st '.sidebar.shown == false' 5
eq "and the title row draws its three buttons again" "$(geo | jq -r '[.title_buttons | keys[] | select(startswith("tab-") | not)] | join(",")')" "eye,host,new-space,palette,sidebar"
finish
