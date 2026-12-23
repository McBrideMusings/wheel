#!/usr/bin/env bash
# A time written in a reply as 2026-10-28T16:04:58Z says this Mac's time under the pointer, and the
# text still drag-selects. Pass a folder to keep pictures of the hover and of the drag.
T="$(cd "$(dirname "$0")" && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

mkdir -p "$SCR/work"
launch_app TZ=America/New_York
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message "The build finished at 2026-10-28T16:04:58Z and the next one starts 2026-10-29T01:30:00+09:00." >/dev/null
app_post "/focus?space=$S" >/dev/null

is() { [ "$(st "$1")" = "$2" ]; }
check "both times are found" poll 20 is '[.chat_times[] | select(.kind == "reply")] | length' 2
check "the first says this Mac's time" is '[.chat_times[] | select(.kind == "reply")][0].says' "12:04pm EDT"
check "the second names its day" is '[.chat_times[] | select(.kind == "reply")][1].says' "Oct 28, 12:30pm EDT"

# The pointer on the middle of time `$1`, resting until its tooltip is painted.
rest_on() {
  read -r X Y < <(st "[.chat_times[] | select(.kind == \"reply\")][$1].at | \"\(.[0]) \(.[1])\"")
  app_post "/pane/click?x=$(echo "$X + 40" | bc -l)&y=$Y&kind=move" >/dev/null
  sleep 0.3
  app_post "/pane/click?x=$(echo "$X + 50" | bc -l)&y=$Y&kind=move" >/dev/null
  sleep 2
}
shows() { app_post "/window/snapshot?path=$SCR/tip.png" >/dev/null; [ "$(st .tooltip)" = "$1" ]; }
rest_on 0
check "hovering the first shows its time" shows "12:04pm EDT"
[ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/time-hover.png" >/dev/null
rest_on 1
check "moving to the second shows its own" shows "Oct 28, 12:30pm EDT"
[ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/time-hover-second.png" >/dev/null

if [ -n "$SHOTS" ]; then
  read -r X Y < <(st '[.chat_times[] | select(.kind == "reply")][0].at | "\(.[0]) \(.[1])"')
  for kind in down drag up; do
    x=$X; [ "$kind" = down ] || x="$(echo "$X + 160" | bc -l)"
    app_post "/pane/click?x=$x&y=$Y&kind=$kind" >/dev/null
  done
  sleep 1
  app_post "/window/snapshot?path=$SHOTS/time-drag.png" >/dev/null
fi
finish
