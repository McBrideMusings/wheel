#!/usr/bin/env bash
# § The artifact picker shows an entry's one-line description (wheel-k5yn): `wheel artifact ls --json`
# gives a described entry its description and one without it null, and the pane picker in the GPUI Mac
# app lists every entry, the one with a two-line description (a problem) included, as a row id
# (`<scope>/<name>`) in `.panes[p].palette.rows`. The picker's description line and its clipping are
# drawn only: they are in the window snapshots, not in /state. Drives the GPUI app against this
# script's own daemon in one space. WHEEL_SHOTS=<dir> keeps the pane snapshots.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
LOOK=gpui

start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj1"
S1="$(w space new --dir "$SCR/proj1")"
LONG="Shows every build the swarm has run today with its result, the worker that ran it, how long it took and the commit it built, refreshed each minute."

w artifact new described --space "$S1" --description "Shows the swarm's builds." >/dev/null
w artifact new plain --space "$S1" >/dev/null
w artifact new longone --space "$S1" --description "$LONG" >/dev/null
w artifact new onmachine --scope machine --space "$S1" --description "A viewer every project can open." >/dev/null
printf '\n[artifacts.twolines]\npath = ".wheel/artifacts/described"\ndescription = """first\nsecond"""\n' >>"$SCR/proj1/wheel.toml"

echo "     ls --json: $(w artifact ls --space "$S1" --json | jq -c "(.artifacts // .) | [.[] | {name, description}]")"
eq "ls --json gives the described entry its description" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"described\") | .description")" "Shows the swarm's builds."
eq "ls --json gives the entry with none null" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"plain\") | .description")" "null"
eq "ls --json gives the long description whole" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"longone\") | .description")" "$LONG"
eq "a two-line description is a problem and no description" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"twolines\") | \"\(.description)|\(.problems[0])\"")" "null|description is more than one line"

launch_app
wait_st '.window_info.windows.windows | length >= 1' 20
app_post "/spacetap?space=$S1" >/dev/null
P="$(w space ls | jq -r --arg s "$S1" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | first')"
w pane kind "$P" empty >/dev/null 2>&1 || true

app_post "/palette?pane=$P&action=open" >/dev/null
check "the picker lists every entry" wait_st ".panes[\"$P\"].palette.rows | length == 5" 10
echo "     rows: $(st -c --arg p "$P" '.panes[$p].palette.rows')"
eq "the rows are the project entries and the machine one" "$(st -c --arg p "$P" '.panes[$p].palette.rows | sort')" '["machine/onmachine","project/described","project/longone","project/plain","project/twolines"]'
app_post "/window/snapshot?path=$SHOTS/picker-description-$LOOK.png" >/dev/null && echo "     shot $SHOTS/picker-description-$LOOK.png"
app_post "/palette?pane=$P&action=close" >/dev/null

# Narrow: two splits leave the last pane under 420 pt wide, where the row clips to one line.
lastpane() { w space ls | jq -r --arg s "$S1" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | last'; }
Q="$P"; for _ in 1 2; do w pane split "$Q" right >/dev/null; Q="$(lastpane)"; done
w pane kind "$Q" empty >/dev/null 2>&1 || true
app_post "/palette?pane=$Q&action=open" >/dev/null
check "the narrow picker lists every entry" wait_st ".panes[\"$Q\"].palette.rows | length == 5" 10
app_post "/window/snapshot?path=$SHOTS/picker-description-narrow-$LOOK.png" >/dev/null && echo "     shot $SHOTS/picker-description-narrow-$LOOK.png"
app_post "/palette?pane=$Q&action=close" >/dev/null

finish
