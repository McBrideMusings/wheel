#!/usr/bin/env bash
# § A hand edit of wheel.toml reaches the open chat and Settings without a restart (wheel-h3z5.8).
# Drives the real Mac app against this script's own daemon: `sed` edits chat.font.size in the
# machine file, then in the space's file; the Settings window's row and the size the open agent
# pane's text is laid out at (`/state` `.panes[<pane>].chat.drawn_font_size`) must follow within
# a second. A file that stops parsing keeps the last good size. The daemon log holds
# `settings file changed <path>: <keys>`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

machine() { printf '[agent.claude]\ncommand = "%s"\n\n[chat.font]\nsize = %s\n' "$FAKE_AGENT" "$1" >"$INST/wheel.toml"; }
machine 14
start_daemon --state-file "$SCR/spaces.json"
SPACE="$(mkspaces 1)"
A="$(w space ls | jq -r --arg s "$SPACE" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$A" agent >/dev/null
w agent send "$A" "a line to draw" >/dev/null
launch_app
check "the app connects" wait_st '.connection == "connected"' 20
app_post "/focus?space=$SPACE" >/dev/null
DRAWN=".panes[\"$A\"].chat.drawn_font_size"
check "the agent pane draws its text at 14" wait_st "$DRAWN == 14" 15
app_post "/settings?action=open" >/dev/null
check "settings opens" wait_st ".settings.open and .settings.loaded and .settings.space == \"$SPACE\"" 10
ROW='.settings.rows[] | select(.key=="chat.font.size") | .value'
eq "the row starts at 14" "$(st "$ROW")" 14

sed -i '' 's/^size = 14/size = 19/' "$INST/wheel.toml"
check "a sed edit of the machine file moves the row to 19 within a second" wait_st "$ROW == \"19\"" 1
check "and the agent pane's text to 19" wait_st "$DRAWN == 19" 1
grep -q "settings file changed $INST/wheel.toml: chat.font.size" "$LOGS"/wheeld*.log && ok "the daemon log names the file and key" || fail "log line" "missing"

printf '[chat.font]\nsize = 21\n' >"$SCR/proj1/wheel.toml"
check "the space's own file wins within a second" wait_st "$ROW == \"21\"" 1
check "and the agent pane's text follows it" wait_st "$DRAWN == 21" 1

printf '[chat.font\nsize = ' >"$INST/wheel.toml"
sleep 1
eq "a file that does not parse keeps the last good size" "$(st "$ROW")" 21
check "and the text keeps it" wait_st "$DRAWN == 21" 1
machine 16
rm "$SCR/proj1/wheel.toml"
check "fixed and the project file gone, the machine's 16 shows" wait_st "$ROW == \"16\"" 2
check "and the text draws at 16" wait_st "$DRAWN == 16" 2
stop_daemon
finish
