#!/usr/bin/env bash
# § 4 The Spaces and Agents title row (ADR-0060): the host/space pill, the session pill with its
# `•••`, then the eye, ⌘ and + (round, 32 pt) at the right edge, and nothing else. Every control keeps
# the same size and place at 1, 3 and 10 spaces and in Agents mode, and stays inside the window; the
# row has no space tabs, and the window opens with the sidebar closed. Reads the real frames from
# `GET /geometry` (`title_buttons`, `viewport`) and `.title.row` in /state, and presses each control
# through `POST /title?id=`: ⌘ and + open the palette, the eye toggles Agents mode, the host pill
# opens the space switcher, the `•••` opens the focused pane's menu (disabled with no focused pane).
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
# frames: every title-row control's frame as one compact JSON object.
frames() { geo | jq -c '.title_buttons'; }
# inside: 1 when every control lies inside the viewport and the round buttons sit right of the pills.
inside() {
  geo | jq -r '. as $x | $x.viewport as $v
    | ([$x.title_buttons[] | select(.[0] < 0 or .[1] < 0 or .[0] + .[2] > $v[0] or .[1] + .[3] > $v[1])] | length) as $out
    | if $out == 0 and ($x.title_buttons["session-pill"] | .[0] + .[2]) <= $x.title_buttons.eye[0] then 1 else 0 end'
}
shot() { [ -n "${WHEEL_SHOTS:-}" ] || return 0; mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/title-row-$1.png" >/dev/null && echo "     shot $WHEEL_SHOTS/title-row-$1.png"; }
press() { app_post "/title?id=$1" >/dev/null; }

echo "     viewport: $(geo | jq -c .viewport)"
eq "the window opens with the sidebar closed" "$(st '.sidebar.open')" "false"
eq "the row holds the two pills and three round buttons, nothing else" "$(geo | jq -r '.title_buttons | keys | join(",")')" "eye,host,new-space,palette,session-actions,session-pill"
eq "the row has no space tabs" "$(geo | jq -r 'has("tabs") or has("tab_strip")')" "false"
eq "the eye, ⌘ and + are 32 pt squares" "$(geo | jq -r '[.title_buttons.eye, .title_buttons.palette, .title_buttons["new-space"] | select(.[2] == 32 and .[3] == 32)] | length')" "3"
eq "the host pill is 150 x 34 and the session pill 240 x 34" "$(geo | jq -r '[.title_buttons.host[2:], .title_buttons["session-pill"][2:]] | map(map(floor)) | tostring')" "[[150,34],[240,34]]"
eq "the buttons sit in order eye, ⌘, + with 10 pt between" "$(geo | jq -r '.title_buttons | [.palette[0] - .eye[0], .["new-space"][0] - .palette[0]] | tostring')" "[42,42]"
eq "the controls sit inside the window, the pills left of the buttons" "$(inside)" "1"
ONE="$(frames)"
shot 1-space

for d in 2 3; do mkdir -p "$SCR/proj$d"; w space new "$SCR/proj$d" >/dev/null; done
wait_st '.window_info.windows.windows[0].spaces | length == 3' 10
sleep 0.4
eq "three spaces move no control" "$(frames)" "$ONE"
shot 3-spaces

for d in 4 5 6 7 8 9 10; do mkdir -p "$SCR/proj$d"; w space new "$SCR/proj$d" >/dev/null; done
wait_st '.window_info.windows.windows[0].spaces | length == 10' 10
sleep 0.4
eq "ten spaces move no control" "$(frames)" "$ONE"
eq "with ten spaces the controls sit inside the window" "$(inside)" "1"
shot 10-spaces

# A press on a space's row is a press on the sidebar; the title row itself has no tab for it.
ACTIVE="$(st '.window_info.windows.windows[0].spaces[-1].id')"
app_post "/focus?space=$ACTIVE" >/dev/null
wait_st ".active == \"$ACTIVE\"" 3
eq "showing another space changes the host pill's label, not its frame" "$(st '.title.row[] | select(.id == "host") | .label')" "proj10"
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
press eye
wait_st '.title.mode == "agents"' 3
eq "the eye shows Agents mode" "$(st '.title.mode')" "agents"
eq "...and draws active" "$(st -c '.title.row[] | select(.id == "eye") | .active')" "true"
eq "...without moving a control" "$(frames)" "$ONE"
shot agents
press eye
wait_st '.title.mode == "spaces"' 3
eq "the eye again returns to Spaces mode" "$(st '.title.mode')" "spaces"
press host
wait_st '.title.menu.kind == "switcher"' 3
eq "the host pill opens the space switcher" "$(st '.title.menu.kind')" "switcher"
app_post "/titlemenu?action=close" >/dev/null
eq "the ••• is disabled while no pane has the focus" "$(st -c '.title.row[] | select(.id == "session-actions") | .enabled')" "false"
PANE="$(st '.spaces[] | select(.id == "'"$ACTIVE"'") | .panes[0]')"
app_post "/focus?pane=$PANE" >/dev/null
wait_st '.title.row[] | select(.id == "session-actions") | .enabled' 3
eq "it is enabled once a pane has the focus" "$(st -c '.title.row[] | select(.id == "session-actions") | .enabled')" "true"
press session-actions
check "the ••• opens that pane's menu" wait_st '.pane_menu != null' 3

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
app_post "/key?keys=ctrl%2Bcmd%2Bs" >/dev/null
wait_st '.sidebar.open == true' 3
sleep 0.5
eq "⌃⌘S opens the sidebar" "$(st '.sidebar.open')" "true"
eq "with the sidebar open the eye, palette and new space left the row for the sidebar" "$(geo | jq -r '.title_buttons | keys | join(",")')" "host,session-actions,session-pill"
eq "the sidebar's top row holds them, 28 pt each, inside 48 pt" "$(st '.sidebar | [.top.eye, .top.palette, .top.new] | map(.[2] == 28 and .[1] + .[3] <= 48) | all')" "true"
eq "the pills start right of the 280 pt sidebar" "$(geo | jq -r '.title_buttons.host[0] > 280')" "true"
shot sidebar-open

finish
