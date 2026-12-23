#!/usr/bin/env bash
# A reply's images in the Mac app: a local one is drawn no taller than chat.images.max_height, a
# web one is not fetched until its placeholder is clicked, and with chat.images.inline off both are
# links. Pass a folder to keep a picture of each state.
T="$(cd "$(dirname "$0")" && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; kill "${WEB_PID:-}" 2>/dev/null; cleanup' EXIT

mkdir -p "$SCR/work" "$SCR/web"
python3 - "$SCR/work/tall.png" "$SCR/web/w.png" <<'EOF'
import struct, sys, zlib
def png(path, w, h, rgb):
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    rows = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
png(sys.argv[1], 300, 600, (10, 132, 255))
png(sys.argv[2], 120, 80, (255, 136, 0))
EOF
WEB_PORT=$((20000 + RANDOM % 20000))
python3 -m http.server "$WEB_PORT" --bind 127.0.0.1 --directory "$SCR/web" >"$SCR/web.log" 2>&1 &
WEB_PID=$!

launch_app
wait_st '.connection == "connected"' 20
w config set --machine chat.images.max_height 100 >/dev/null
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
WEB="http://127.0.0.1:$WEB_PORT/w.png"
w pane start "$P" agent --message "Local:

![tall](tall.png)

Web:

$WEB" >/dev/null
app_post "/focus?space=$S" >/dev/null
shot() { [ -z "$SHOTS" ] || { sleep 1; app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null; }; }

is() { [ "$(st "$1")" = "$2" ]; }
fetches() { grep -c 'GET /w.png' "$SCR/web.log"; }
check "the local image loads" poll 20 is '[.chat_images[][] | select(.source == "tall.png" and .loaded)] | length' 1
check "it draws no taller than chat.images.max_height" is '.chat_images[][] | select(.source == "tall.png") | .drawn[1] | floor' 100
check "the web image is not fetched before a click" test "$(fetches)" = 0
shot images-before-click
AGENT="$(st '[.chat_images | keys[]][0]')"
check "a click on its placeholder" app_post "/link?agent=$AGENT&label=$(jq -rn --arg l "Load image from 127.0.0.1:$WEB_PORT" '$l|@uri')&do=click"
check "loads it" poll 20 is '[.chat_images[][] | select(.remote and .loaded)] | length' 1
check "with one fetch" test "$(fetches)" = 1
curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data again "http://127.0.0.1:$DEBUG_PORT/agent?agent=$AGENT" >/dev/null
sleep 3
check "a later row keeps the web image" is '[.chat_images[][] | select(.remote and .loaded)] | length' 1
check "and does not fetch it again" test "$(fetches)" = 1
shot images-loaded
w config set --machine chat.images.inline false >/dev/null
check "with chat.images.inline off the local image is a link" poll 10 app_post "/link?agent=$AGENT&label=tall&do=hover"
check "that names the file in the agent's folder" poll 5 is '.link_hover.address | endswith("/work/tall.png")' true
shot images-off
finish
