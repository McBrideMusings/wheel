#!/usr/bin/env bash
# § 4 The Spaces and Agents title row (ADR-0061, ADR-0064): the session pill, a tab per space of the
# session, then +, the pinned views (a fresh install pins Agents), More and ⌘ (bare glyphs, 28 pt) at
# the right edge, and nothing else, in a 40 pt row under a transparent title bar. The pill and the
# glyph buttons keep their size and place at 1, 3 and 10 spaces, and the view buttons and ⌘ in Agents
# mode; the tabs are 240 pt while they fit and narrow to stay left of +; everything stays inside the
# window, and the window opens with the sidebar closed. Reads the real frames from `GET /geometry`
# (`title_buttons`, `viewport`) and `.title.row` in /state, and presses each control through
# `POST /title?id=`: ⌘ and + open the palette, Agents' button shows Agents and, lit, Spaces again,
# More opens the list of Spaces and every view, the session pill opens the space switcher, a tab
# shows its space.
# Processes, Pin on Top and the sidebar have no button here; they run from the palette and ⌃⌘S.
# With WHEEL_SHOTS set it saves the window with 1, 3 and 10 spaces.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 1))
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.window_info.windows.windows[0].spaces | length == 1)' 20

geo() { app_get /geometry; }
# frames: the session pill's and the round buttons' frames as one compact JSON object.
frames() { geo | jq -c '.title_buttons | with_entries(select(.key | startswith("tab-") | not))'; }
# tabs: each tab's frame, left to right.
tabs() { geo | jq -c '[.title_buttons | to_entries[] | select(.key | startswith("tab-")) | .value] | sort_by(.[0])'; }
# views: the view buttons' and ⌘'s frames, which keep their place in every mode.
views() { geo | jq -c '.title_buttons | {"view-agents", more, palette}'; }
# inside: 1 when every control lies inside the viewport and the last tab ends left of +.
inside() {
  geo | jq -r '. as $x | $x.viewport as $v
    | ([$x.title_buttons[] | select(.[0] < 0 or .[1] < 0 or .[0] + .[2] > $v[0] or .[1] + .[3] > $v[1])] | length) as $out
    | ([$x.title_buttons | to_entries[] | select(.key | startswith("tab-")) | .value | .[0] + .[2]] | max // 0) as $end
    | if $out == 0 and $end <= $x.title_buttons["new-space"][0] then 1 else 0 end'
}
shot() { [ -n "${WHEEL_SHOTS:-}" ] || return 0; mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/title-row-$1.png" >/dev/null && echo "     shot $WHEEL_SHOTS/title-row-$1.png"; }
press() { app_post "/title?id=$1" >/dev/null; }

echo "     viewport: $(geo | jq -c .viewport)"
eq "the window opens with the sidebar closed" "$(st '.sidebar.open')" "false"
eq "the row holds the sidebar button, the session pill, the space's tab, +, Agents, More and ⌘, nothing else" "$(geo | jq -r '.title_buttons | keys | join(",")')" "host,more,new-space,palette,sidebar,tab-${IDS[0]},view-agents"
eq "the one tab is the shown space's, marked, with a tile per pane and no badge" "$(st -c '.title.row[] | select(.id == "tab-'"${IDS[0]}"'") | [.active, (.marks | type), .badge]')" '[true,"array",null]'
eq "+, Agents, More and ⌘ are 28 pt squares" "$(geo | jq -r '[.title_buttons["new-space"], .title_buttons["view-agents"], .title_buttons.more, .title_buttons.palette | select(.[2] == 28 and .[3] == 28)] | length')" "4"
eq "the session pill is 150 x 30 and a tab 240 x 30" "$(geo | jq -r '[.title_buttons.host[2:], .title_buttons["tab-'"${IDS[0]}"'"][2:]] | map(map(floor)) | tostring')" "[[150,30],[240,30]]"
eq "the buttons sit in order +, Agents, More, ⌘ with 6 pt between" "$(geo | jq -r '.title_buttons | [.["view-agents"][0] - .["new-space"][0], .more[0] - .["view-agents"][0], .palette[0] - .more[0]] | tostring')" "[34,34,34]"
eq "the controls sit inside the window, the pills left of the buttons" "$(inside)" "1"
ONE="$(frames)"
shot 1-space

for d in 2 3; do mkdir -p "$SCR/proj$d"; w space new --dir "$SCR/proj$d" >/dev/null; done
wait_st '.window_info.windows.windows[0].spaces | length == 3' 10
sleep 0.4
eq "three spaces move no control" "$(frames)" "$ONE"
eq "three tabs, 240 pt each, 4 pt apart" "$(tabs | jq -c '[map(.[2] | floor), [range(1; length) as $i | (.[$i][0] - .[$i-1][0] - .[$i-1][2] | round)]]')" "[[240,240,240],[4,4]]"
shot 3-spaces

for d in 4 5 6 7 8 9 10; do mkdir -p "$SCR/proj$d"; w space new --dir "$SCR/proj$d" >/dev/null; done
wait_st '.window_info.windows.windows[0].spaces | length == 10' 10
sleep 0.4
eq "ten spaces move no control" "$(frames)" "$ONE"
eq "with ten spaces the controls sit inside the window" "$(inside)" "1"
shot 10-spaces

eq "with ten spaces the tabs narrowed to 100 pt and the row holds seven" "$(tabs | jq -c '[length, (map(.[2] | floor) | unique)]')" "[7,[100]]"
# A press on a tab shows its space and marks its tab: the last tab the row holds.
ACTIVE="$(geo | jq -r '.title_buttons | to_entries | map(select(.key | startswith("tab-"))) | max_by(.value[0]) | .key | ltrimstr("tab-")')"
press "tab-$ACTIVE"
wait_st ".active == \"$ACTIVE\"" 3
eq "a press on a tab shows its space" "$(st '.active')" "$ACTIVE"
eq "...and marks that tab alone" "$(st -c '[.title.row[] | select(.active and (.id | startswith("tab-"))) | .id]')" "[\"tab-$ACTIVE\"]"
eq "...and no control moved" "$(frames)" "$ONE"

# Each control, pressed with ten spaces.
press palette
wait_st '.palette.open == true' 3
eq "⌘ opens the command palette" "$(st '.palette.mode')" "root"
app_post "/palette?action=close" >/dev/null
press new-space
wait_st '.palette.open == true' 3
eq "+ opens the new-space palette" "$(st '.palette.mode')" "new_space"
app_post "/palette?action=close" >/dev/null
VIEWS="$(views)"
press more
wait_st '.title.menu.kind == "mode"' 3
eq "More opens the list: Spaces first, then every view, Agents marked pinned" "$(st -c '[.title.menu.rows[] | .id]')" '["mode:spaces","mode:agents"]'
app_post "/titlemenu?action=close" >/dev/null
press view-agents
wait_st '.title.mode == "agents"' 3
eq "Agents' button shows Agents mode" "$(st '.title.mode')" "agents"
eq "...and draws lit" "$(st -c '.title.row[] | select(.id == "view-agents") | .active')" "true"
eq "...without moving a view button or ⌘" "$(views)" "$VIEWS"
shot agents
press view-agents
wait_st '.title.mode == "spaces"' 3
eq "the lit button returns to Spaces mode" "$(st '.title.mode')" "spaces"
press host
wait_st '.title.menu.kind == "switcher"' 3
eq "the session pill opens the space switcher" "$(st '.title.menu.kind')" "switcher"
app_post "/titlemenu?action=close" >/dev/null

# The controls the row dropped run from the palette and the keyboard.
app_post "/key?keys=escape" >/dev/null
app_post "/action?id=pin-on-top" >/dev/null
wait_st '.title.pinned == true' 3
eq "Pin on Top from the palette actions pins the window" "$(st '.title.pinned')" "true"
app_post "/action?id=pin-on-top" >/dev/null
wait_st '.title.pinned == false' 3
eq "and again unpins it" "$(st '.title.pinned')" "false"
app_post "/action?id=processes" >/dev/null
wait_st ".processes_card.space == \"$ACTIVE\"" 5
eq "Processes opens its card for the shown space" "$(st '.processes_card.space')" "$ACTIVE"
app_post "/key?keys=escape" >/dev/null
eq "the sidebar button sits left of the session pill, where the sidebar's toggle sits" "$(geo | jq -c '.title_buttons | [.sidebar, (.sidebar[0] + .sidebar[2] < .host[0])]')" "[[88.0,6.0,28.0,28.0],true]"
press sidebar
wait_st '.sidebar.open == true' 3
sleep 0.5
eq "the sidebar button opens the sidebar" "$(st '.sidebar.open')" "true"
app_post "/sidebarpress?id=toggle" >/dev/null
wait_st '.sidebar.open == false' 3
eq "the sidebar's toggle, in the same place, closes it" "$(st '.sidebar.open')" "false"
app_post "/key?keys=ctrl%2Bcmd%2Bs" >/dev/null
wait_st '.sidebar.open == true' 3
sleep 0.5
eq "⌃⌘S opens the sidebar" "$(st '.sidebar.open')" "true"
eq "with the sidebar open the views button, palette and new space left the row for the sidebar" "$(geo | jq -r '[.title_buttons | keys[] | select(startswith("tab-") | not)] | join(",")')" "host"
eq "the sidebar's top row holds them, 28 pt each, inside 40 pt" "$(st '.sidebar | [.top.eye, .top.palette, .top.new] | map(.[2] == 28 and .[1] + .[3] <= 40) | all')" "true"
eq "the pills start right of the 280 pt sidebar" "$(geo | jq -r '.title_buttons.host[0] > 280')" "true"
shot sidebar-open

finish
