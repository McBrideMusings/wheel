#!/usr/bin/env bash
# Every mark a chart block draws, in the hidden Mac app, one reply per chart, and one block that is
# not drawn, showing its reason. Pass a folder to keep pictures.
T="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$T/../../../.." && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

mkdir -p "$SCR/work"
launch_app
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null
app_post "/focus?space=$S" >/dev/null

. "$T/chart-specs.sh"
is() { [ "$(st "$1")" = "$2" ]; }
for i in "${!names[@]}"; do
  name="${names[$i]}"
  w agent send "$P" "$(printf '%s:\n\n```chart\n%s\n```' "$name" "${specs[$i]}")" --timeout 30 >/dev/null
  drawn=true; [ "$name" = undrawn ] && drawn=false
  check "$name" poll 20 is "[.chat_charts[][]] | length == $((i + 1)) and (last | .drawn) == $drawn" true
  [ "$drawn" = true ] || check "$name says why" is '[.chat_charts[][]] | last | .error' 'mark "geoshape" is not drawn'
  sleep 1
  [ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/$name.png" >/dev/null
done
finish
