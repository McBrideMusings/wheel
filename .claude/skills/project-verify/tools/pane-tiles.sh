#!/usr/bin/env bash
# § 4 Pane tiles: a terminal pane's tile shows the program holding its foreground, as Rex's tabs
# do. wheeld samples the program every 2 s and lists it on the pane (`program`: name, path tail,
# argv0, the script an interpreter runs); the app draws the program's mark on its colour in the
# space's tab, the pane header and the sidebar's pane row, and the kind's lettermark (`>_`) at a shell
# prompt. Reads `.panes[].program` and `.panes[].tile` and the tab's `.marks` in /state, and saves
# each state with WHEEL_SHOTS set.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 1))
P="$(w space ls | jget spaces.0.root.id)"
w pane start "$P" terminal >/dev/null
launch_app
wait_st '.window_info.windows.windows | length == 1' 20

shot() { [ -n "${WHEEL_SHOTS:-}" ] || return 0; mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/pane-tiles-$1.png" >/dev/null && echo "     shot $WHEEL_SHOTS/pane-tiles-$1.png"; }
program() { w space ls | jq -r '.spaces[0].root.program.name // "none"'; }
tile() { st -r '.panes["'"$P"'"].tile'; }
marks() { st -c '.title.row[] | select(.id == "tab-'"${IDS[0]}"'") | .marks'; }

wait_st '.panes["'"$P"'"].tile == ">_"' 10
eq "a shell at its prompt has the terminal's lettermark" "$(tile)" ">_"
eq "the space's tab draws the same tile" "$(marks)" '[">_"]'
shot shell

w term send "$P" "sleep 60" --enter
wait_st '.panes["'"$P"'"].tile == "sleep"' 10
eq "wheeld names the foreground program" "$(program)" "sleep"
eq "the pane's tile is the program's" "$(tile)" "sleep"
eq "the tab's tile follows" "$(marks)" '["sleep"]'
check "no argument text reaches the layout" bash -c "! '$WHEEL' space ls | grep -q '\"60\"'"
shot sleep

w term send "$P" --key ctrl-c
w term send "$P" "vim -u NONE" --enter
wait_st '.panes["'"$P"'"].tile == "vim"' 10
eq "a program with a brand mark draws it" "$(tile)" "vim"
shot vim
app_post "/sidebar?open=true" >/dev/null
wait_st '.sidebar.open' 5
shot vim-sidebar
app_post "/sidebar?open=false" >/dev/null

w term send "$P" --key esc
w term send "$P" ':q!' --enter
wait_st '.panes["'"$P"'"].tile == ">_"' 10
eq "back at the prompt the lettermark returns" "$(tile)" ">_"
check "and wheeld lists the shell (macOS runs /bin/sh as bash)" bash -c "case \"$(program)\" in sh|bash) ;; *) exit 1;; esac"
finish
