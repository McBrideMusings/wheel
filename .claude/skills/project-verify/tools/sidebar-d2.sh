#!/usr/bin/env bash
# The optional sidebar: 280 pt, closed at launch. Shown, it holds the toggle, the eye, ⌘ and + in
# its top row (the title row draws none of them), a host heading, a divider per session, one 30 pt
# row per tab (a space, never a pane) whose 20 pt tile stacks one more tile per further pane, and
# settings and add host at the bottom. A host's heading folds its sessions away and holds New Session. The first session holds A (two agent panes, one
# waiting on a permission, one working), B (an agent whose turn ended) and ten more spaces; the
# session "side" holds D (a terminal). Shots go to $WHEEL_SHOTS (default $SCR/shots): sidebar-hidden,
# sidebar-shown, sidebar-other-session, sidebar-scroll-bottom, sidebar-folded.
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
SIDE="$(w session new side)"
w session move "$D" "$SIDE" >/dev/null
w pane start "$PA1" agent >/dev/null
w pane start "$PA2" agent >/dev/null
w pane start "$PB" agent --message "hello" >/dev/null
w pane start "$PD" terminal >/dev/null
bg() { "$@" >/dev/null 2>&1 & }
bg w agent send "$PA1" "permission please"
bg w agent send "$PA2" "work slowly 600"
# Twenty more spaces make more tab rows than the window is tall, so the list has to scroll.
for n in $(seq 1 20); do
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
eq "a divider per session" "$(st '.sidebar.sessions | length')" "2"
eq "one row per tab, never one per pane" "$(st '.sidebar.rows | length')" "$(st '.spaces | length')"
eq "every tab row is 30 pt tall" "$(st -c '[.sidebar.rows[].frame[3]] | unique')" "[30.0]"
eq "A's two panes stack one tile behind the first" "$(st --arg s "$A" '.sidebar.rows[] | select(.id==$s) | .stack')" "1"
eq "B's one pane stacks none" "$(st --arg s "$B" '.sidebar.rows[] | select(.id==$s) | .stack')" "0"
eq "three panes stack two" "$(st '[.sidebar.rows[] | select(.panes == 3) | .stack] | unique | join(",")')" "2"
eq "D sits under the side session's divider" "$(st --arg s "$D" --arg n "$SIDE" '.sidebar | (.sessions[] | select(.session==$n) | .frame[1]) as $y | (.rows[] | select(.id==$s) | [.session == $n, .frame[1] > $y] | all)')" "true"
eq "A's tab takes its most urgent pane's dot" "$(st --arg s "$A" '.sidebar.rows[] | select(.id==$s) | [.status, .dot] | join(" ")')" "needs_you true"
shot shown

app_post "/spacetap?space=$D" >/dev/null
check "a press on a tab of another session shows that session and the tab" wait_st ".active == \"$D\" and ([.sidebar.rows[] | select(.active) | .id] == [\"$D\"])" 5
sleep 1
shot other-session
app_post "/spacetap?space=$A" >/dev/null
check "and back" wait_st ".active == \"$A\"" 5

# The list scrolls between the top row and the bottom row; both stay put.
app_post "/sidebar/scroll?y=0" >/dev/null
sleep 0.5
shot scroll-top
eq "the list holds more than its window" "$(st '.sidebar | .content > .list[3]')" "true"
TOP_ROW="$(st -c '.sidebar.top')"
FIRST_Y="$(st '.sidebar.rows[0].frame[1]')"
app_post "/sidebar/scroll?y=end" >/dev/null
check "the list scrolled to its end" wait_st '.sidebar | .scroll > 0 and ((.scroll + .list[3] - .content) | fabs) < 1' 5
sleep 0.5
shot scroll-bottom
LAST="$(st -c '.sidebar.rows[-1].frame')"
eq "the last tab ends at the bottom of the list" "$(jq -n --argjson f "$LAST" --argjson l "$(st -c '.sidebar.list')" '($f[1] + $f[3] + 5 - ($l[1] + $l[3])) | fabs < 1')" "true"
eq "a host with sessions has no New Session row" "$(st '.sidebar.new_sessions | length')" "0"
eq "the first tab moved up by the scroll" "$(st --argjson y "$FIRST_Y" '.sidebar | (.rows[0].frame[1] - ($y - .scroll)) | fabs < 1')" "true"
eq "the top row did not move" "$(st -c '.sidebar.top')" "$TOP_ROW"
eq "the window itself did not scroll" "$(geo | jq -c '.viewport')" "[1400.0,900.0]"
app_post "/sidebar/scroll?y=0" >/dev/null

# A pane dragged over a tab row lands in that space; over the top row or the bottom row, scrolled
# or not, it lands in none.
away() { app_post "/panedrag?action=hover&target=at:$1,$2" >/dev/null; st '.sidebar.pane_drag.away'; }
app_post "/panedrag?action=start&pane=$PA1" >/dev/null
BY="$(st --arg s "$B" '.sidebar.rows[] | select(.id==$s) | .frame[1]')"
eq "a pane over a tab row lands in that space" "$(away 20 "$(jq -n "$BY + 10")")" "the end of space $B"
eq "a pane over the top row lands in no space" "$(away 20 20)" "null"
eq "a pane over the bottom row lands in no space" "$(away 20 840)" "null"
app_post "/sidebar/scroll?y=end" >/dev/null
sleep 0.3
LASTID="$(st '.sidebar.rows[-1].id')"
LY="$(st '.sidebar.rows[-1].frame[1]')"
eq "scrolled: a pane over the last tab lands in it" "$(away 20 "$(jq -n "$LY + 10")")" "the end of space $LASTID"
eq "scrolled: the top row over the scrolled-out first tab takes no pane" "$(away 20 30)" "null"
app_post "/panedrag?action=cancel" >/dev/null
app_post "/sidebar/scroll?y=0" >/dev/null

# A tab dragged among another session's tabs moves into that session.
app_post "/spacedrag?action=start&space=$B" >/dev/null
app_post "/spacedrag?action=hover&target=session:$SIDE:0" >/dev/null
eq "the drag names the session and index" "$(st '.sidebar.drag | [.insertion_session, .insertion] | join(" ")')" "$SIDE 0"
app_post "/spacedrag?action=drop" >/dev/null
check "the tab is first in the side session" wait_st "[.sidebar.rows[] | select(.session == \"$SIDE\") | .id] == [\"$B\", \"$D\"]" 10

# The heading's fold hides the host's sessions and keeps the heading; its New Session makes one.
eq "the heading's New Session and fold sit inside it" "$(st '.sidebar.hosts[0] | .frame as $h | [.new, .fold] | map(.[0] >= $h[0] and .[0] + .[2] <= $h[0] + $h[2] and .[1] >= $h[1] and .[1] + .[3] <= $h[1] + $h[3]) | all')" "true"
app_post "/sidebarpress?id=fold" >/dev/null
check "the fold hides every session and tab of the host" wait_st '.sidebar.hosts[0].collapsed == true and (.sidebar.rows | length) == 0 and (.sidebar.sessions | length) == 0' 5
eq "a folded host shows no New Session row" "$(st '.sidebar.new_sessions | length')" "0"
check "the window's record keeps the fold" wait_st '.window_info.windows.windows[0].collapsed == ["local"]' 5
sleep 0.5
shot folded
app_post "/sidebarpress?id=fold" >/dev/null
check "the fold again shows them" wait_st '.sidebar.hosts[0].collapsed == false and (.sidebar.rows | length) == (.spaces | length)' 5
SESSIONS="$(st '.sidebar.sessions | length')"
app_post "/sidebarpress?id=new-session" >/dev/null
check "the heading's New Session makes a session on this host" wait_st ".sidebar.sessions | length == $SESSIONS + 1" 10

app_post "/sidebarpress?id=views" >/dev/null
check "the sidebar's views button opens the list of Spaces and every view" wait_st '.title.menu.kind == "mode" and .title.menu.rows[0].id == "mode:spaces"' 5
app_post "/titlemenu?action=close" >/dev/null
app_post "/sidebarpress?id=palette" >/dev/null
check "the sidebar's ⌘ opens the command palette" wait_st '.palette.open == true' 5
app_post "/key?keys=escape" >/dev/null
app_post "/sidebarpress?id=toggle" >/dev/null
check "the toggle hides the sidebar" wait_st '.sidebar.shown == false' 5
eq "and the title row draws its three buttons again" "$(geo | jq -r '[.title_buttons | keys[] | select(startswith("tab-") | not)] | join(",")')" "eye,host,new-space,palette,sidebar"
finish
