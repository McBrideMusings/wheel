#!/usr/bin/env bash
# § 4 Renaming and `wheel window`, the daemon's half: space names are wheeld's and survive a restart,
# and with no Mac app attached the window commands fail and say so. `wheel window` against the GPUI
# app (new, ls, move, rename, close) is clients/gpui/src/bin/check.rs `window_commands`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
trap cleanup EXIT

start_daemon --state-file "$SCR/spaces.json"
for n in plex-db-ex reddit-poker wheel; do mkdir -p "$SCR/$n"; done
A="$(w space new --dir "$SCR/plex-db-ex")" B="$(w space new --dir "$SCR/reddit-poker")" C="$(w space new --dir "$SCR/wheel")"

# With no Mac app attached the window commands fail and say so; space commands do not need it.
expect_exit_out 6 "no Mac app attached" "window ls fails with no app" w window ls
expect_exit_out 6 "no Mac app attached" "space move fails with no app" w space move "$A" background
expect_exit 0 "space rename needs no Mac app" w space rename "$A" "plex"
eq "the space is renamed" "$(w space ls | jq -r --arg s "$A" '.spaces[] | select(.id==$s) | .name')" "plex"
expect_exit 0 "a space is renamed by its name" w space rename plex "plex-db"
eq "the new name is found by name" "$(w space ls | jq -r --arg s "$A" '.spaces[] | select(.id==$s) | .name')" "plex-db"
expect_exit_out 6 "needs a name" "an empty name is refused by the daemon" w space rename "$A" "  "
expect_exit_out 6 "no space nope; the spaces are" "an unknown space says which spaces exist" w space rename nope x
restart_daemon
eq "the name survives a daemon restart" "$(w space ls | jq -r --arg s "$A" '.spaces[] | select(.id==$s) | .name')" "plex-db"

finish
