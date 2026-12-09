#!/usr/bin/env bash
# § A saved URL registers as an artifact that opens in a browser pane (wheel-47eg): a `url` entry
# is a row in the pane picker, and choosing it in an empty pane makes that pane a
# browser pane on the URL. Drives the GPUI Mac app (picker rows as `<scope>/<name>` ids, typing and
# Return through `/type` and `/key`) against this script's own daemon and a local HTTP server
# standing in for serve-sim. WHEEL_SHOTS=<dir> keeps the window snapshot.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS" "$SCR/site"
LOOK=gpui

printf '<!doctype html><title>serve-sim stand-in</title><h1>url entry page</h1>\n' >"$SCR/site/index.html"
SITE_PORT="$(pick_port)"
python3 -m http.server "$SITE_PORT" --bind 127.0.0.1 --directory "$SCR/site" >"$SCR/site.log" 2>&1 &
BG_PIDS+=("$!")
poll 20 curl -sf "http://127.0.0.1:$SITE_PORT/" >/dev/null
URL="http://127.0.0.1:$SITE_PORT/"

start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj1"
S1="$(w space new --dir "$SCR/proj1")"
w artifact new sim --page "$URL" --space "$S1" >/dev/null
echo "     ls: $(w artifact ls --space "$S1" --json | jq -c "(.artifacts // .) | [.[] | {name, url}]")"
eq "ls --json carries the entry's url" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"sim\") | .url")" "$URL"
eq "the url entry has no problems" "$(w artifact ls --space "$S1" --json | jq -r "(.artifacts // .) | .[] | select(.name == \"sim\") | .problems | length")" "0"

launch_app
wait_st '.window_info.windows.windows | length >= 1' 20
app_post "/spacetap?space=$S1" >/dev/null
P="$(w space ls | jq -r --arg s "$S1" '[.spaces[] | select(.id == $s)][0] | [.. | objects | select(.id? and .kind?) | .id] | first')"
w pane kind "$P" empty >/dev/null 2>&1 || true
app_post "/pane/focused?pane=$P" >/dev/null

app_post "/palette?pane=$P&action=open" >/dev/null
check "the picker lists the url entry" wait_st ".panes[\"$P\"].palette.rows | index(\"project/sim\") != null" 10
echo "     rows: $(st -c --arg p "$P" '.panes[$p].palette.rows')"
app_post "/type?text=sim" >/dev/null
check "typing sim leaves its row" wait_st ".panes[\"$P\"].palette.query == \"sim\" and (.panes[\"$P\"].palette.rows == [\"project/sim\"])" 10
app_post "/key?keys=enter" >/dev/null
check "the pane becomes a browser pane" wait_st ".panes[\"$P\"].kind == \"browser\"" 10
echo "     pane: $(st -c --arg p "$P" '.panes[$p] | {kind, url, status, browser}')"
eq "the daemon reports the pane as a browser on the url" "$(w space ls | jq -r --arg p "$P" '[.. | objects | select(.id? == $p)][0] | "\(.kind) \(.url)"')" "browser $URL"
eq "the app's pane carries the url" "$(st --arg p "$P" '.panes[$p].url')" "$URL"
app_post "/window/snapshot?path=$SHOTS/picker-url-entry-$LOOK.png" >/dev/null && echo "     shot $SHOTS/picker-url-entry-$LOOK.png"
finish
