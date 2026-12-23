#!/usr/bin/env bash
# A reply's ```svg block in the Mac app: it draws as a picture, a script in it runs nothing and an
# address outside it is never fetched, and a broken one keeps its source with the reason under it.
# Pass a folder to keep a picture.
T="$(cd "$(dirname "$0")" && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; kill "${WEB_PID:-}" 2>/dev/null; cleanup' EXIT

mkdir -p "$SCR/work" "$SCR/web"
WEB_PORT=$((20000 + RANDOM % 20000))
python3 -m http.server "$WEB_PORT" --bind 127.0.0.1 --directory "$SCR/web" >"$SCR/web.log" 2>&1 &
WEB_PID=$!

launch_app
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
H="http://127.0.0.1:$WEB_PORT"
w pane start "$P" agent --message "Picture:

\`\`\`svg
<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\">
<script>alert(1)</script><image href=\"$H/a.png\" width=\"10\" height=\"10\"/>
<rect width=\"200\" height=\"80\" rx=\"8\" fill=\"#0a84ff\" style=\"background:url($H/b)\"/>
<circle cx=\"40\" cy=\"40\" r=\"24\" fill=\"#ff8800\"/><text x=\"80\" y=\"46\" font-size=\"18\" fill=\"white\">Drawn SVG</text>
</svg>
\`\`\`

Broken:

\`\`\`svg
<svg><rect></svg>
\`\`\`" >/dev/null
app_post "/focus?space=$S" >/dev/null

is() { [ "$(st "$1")" = "$2" ]; }
check "the svg block draws" poll 20 is '[.chat_diagrams[][] | select(.kind == "svg" and .drawn)] | length' 1
check "at its own size" is '.chat_diagrams[][] | select(.kind == "svg" and .drawn) | [.width, .height] | map(floor) | join("x")' 200x80
check "a broken one says why" is '[.chat_diagrams[][] | select(.kind == "svg" and .error != null)] | length' 1
sleep 2
check "nothing outside it was fetched" test "$(grep -c GET "$SCR/web.log")" = 0
[ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/svg.png" >/dev/null
finish
