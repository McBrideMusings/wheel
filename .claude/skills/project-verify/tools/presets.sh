#!/usr/bin/env bash
# § Presets: `wheel preset` saves an area's settings under a name, writes them back, marks the one
# in force, keeps them across a restart and removes them. Areas do not touch each other.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
start_daemon --state-file "$SCR/spaces.json"

value() { [ "$(w config get "$1")" = "$2" ]; }
current() { w preset ls --json | jq -e --arg a "$1" --arg n "$2" '.[] | select(.area==$a and .name==$n) | .current' >/dev/null; }
listed() { w preset ls --json | jq -e --arg a "$1" --arg n "$2" 'any(.[]; .area==$a and .name==$n)' >/dev/null; }
set_() { w config set --machine "$1" "$2" >/dev/null; }

set_ chat.font.size 18
set_ chat.font.family serif
w preset save chat "Big serif" >/dev/null
check "a saved preset is current" current chat "Big serif"
w preset save terminal Plain >/dev/null
set_ interface.font.size 16
w preset save interface Roomy >/dev/null
set_ interface.font.size 14
w preset use interface Roomy >/dev/null
check "an interface preset writes its size" value interface.font.size 16
check "and leaves chat alone" value chat.font.size 18
check "a project file cannot set the interface's font" test "$(w config set interface.font.size 15 2>&1 | grep -ci 'machine')" -ge 1
set_ chat.font.size 12
set_ chat.density compact
set_ terminal.font.size 20
unmarked() { ! current "$@"; }
check "a changed value unmarks it" unmarked chat "Big serif"
w preset use chat "Big serif" >/dev/null
check "using it writes its size" value chat.font.size 18
check "and its face" value chat.font.family serif
check "and takes back a key it left at the default" value chat.density comfortable
check "the terminal is left alone" value terminal.font.size 20
stop_daemon
start_daemon --state-file "$SCR/spaces.json"
check "presets survive a restart" listed chat "Big serif"
w preset save chat "v1.2" >/dev/null
w preset rm chat "v1.2" >/dev/null
check "a name with a dot can be removed" test "$(w preset ls --json | jq '[.[] | select(.name=="v1.2")] | length')" = 0
w preset rm chat "Big serif" >/dev/null
check "a removed preset is not listed" test "$(w preset ls --json | jq '[.[] | select(.area=="chat")] | length')" = 0
check "using a missing one is refused" test "$(w preset use chat nope 2>&1 | grep -c 'no chat preset named nope')" = 1
finish
