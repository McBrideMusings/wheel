#!/usr/bin/env bash
# § A hand edit of wheel.toml reaches the open chat and Settings without a restart (wheel-h3z5.8).
# Drives the real Mac app against this script's own daemon: `sed` edits chat.font.size in the
# machine file, then in the space's file; the Settings window's row must follow within a second.
# A file that stops parsing keeps the last good size. The daemon log holds
# `settings file changed <path>: <keys>`. The GPUI chat does not draw at chat.font.size, so the
# Swift app's check that an open agent pane's text follows the edit is not made.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

printf '[chat.font]\nsize = 14\n' >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
SPACE="$(mkspaces 1)"
launch_app
check "the app connects" wait_st '.connection == "connected"' 20
app_post "/focus?space=$SPACE" >/dev/null
app_post "/settings?action=open" >/dev/null
check "settings opens" wait_st ".settings.open and .settings.loaded and .settings.space == \"$SPACE\"" 10
ROW='.settings.rows[] | select(.key=="chat.font.size") | .value'
eq "the row starts at 14" "$(st "$ROW")" 14

sed -i '' 's/^size = 14/size = 19/' "$INST/wheel.toml"
check "a sed edit of the machine file moves the row to 19 within a second" wait_st "$ROW == \"19\"" 1
grep -q "settings file changed $INST/wheel.toml: chat.font.size" "$LOGS"/wheeld*.log && ok "the daemon log names the file and key" || fail "log line" "missing"

printf '[chat.font]\nsize = 21\n' >"$SCR/proj1/wheel.toml"
check "the space's own file wins within a second" wait_st "$ROW == \"21\"" 1

printf '[chat.font\nsize = ' >"$INST/wheel.toml"
sleep 1
eq "a file that does not parse keeps the last good size" "$(st "$ROW")" 21
printf '[chat.font]\nsize = 16\n' >"$INST/wheel.toml"
rm "$SCR/proj1/wheel.toml"
check "fixed and the project file gone, the machine's 16 shows" wait_st "$ROW == \"16\"" 2
stop_daemon
finish
