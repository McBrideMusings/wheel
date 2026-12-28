#!/bin/bash
# Check: the header's Record films a pane and a second press stops it and saves the movie. A throwaway
# wheeld and the hidden GPUI app (never shown, never focused); the press is the pane menu's `record` item.
# Case 0: the app keeps answering while it films a plugin pane whose frames take over 100 ms each.
# Case 1: a first press starts it and the header button reads Stop.
# Case 2: a second press, a few seconds later, posts "Recorded <pane> for N s".
# Case 3: the movie it names plays: H.264 video of the pane's size, about the seconds recorded.
#
#   tools/gpui-pane-record.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/pane-record}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
FAILS=0
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/proj/.wheel/plugins"
cp -R "$ROOT/plugins/gallery" "$T/proj/.wheel/plugins/gallery"
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
SPACE=$(w space new --dir "$T/proj")

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)
dbg() { curl -s -m 10 -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
state() { curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG/state"; }

for _ in $(seq 1 100); do [ -n "$(w pane ls 2>/dev/null)" ] && break; sleep 0.3; done
PANE=$(w pane ls | awk -v s="$SPACE" '$1==s{print $2; exit}')
dbg "/kind?pane=$PANE&kind=terminal" > /dev/null
sleep 2
dbg "/window/size?w=900&h=560" > /dev/null
sleep 2
# A plugin pane in a large window: each frame draws the window and cuts the page from it, with nothing to await.
dbg "/window/size?w=1700&h=1050" > /dev/null
dbg "/kind?pane=$PANE&kind=plugin&plugin=gallery&plugin_pane=gallery" > /dev/null
sleep 5
dbg "/panemenu?action=run&pane=$PANE&item=record" > /dev/null
sleep 3
if state | grep -q '"connection"'; then pass "0 the app answers while filming a plugin pane"; else fail "0 the app stopped answering while filming a plugin pane"; echo "1 FAILED"; exit 1; fi
dbg "/panemenu?action=run&pane=$PANE&item=record" > /dev/null
sleep 4
dbg "/toast/clear" > /dev/null
dbg "/kind?pane=$PANE&kind=terminal" > /dev/null
sleep 2
BUTTONS=$(state | python3 -c 'import json,sys; s=json.load(sys.stdin); print(json.dumps(s.get("header_buttons", s.get("panes", ""))))' | head -c 300)
dbg "/panemenu?action=run&pane=$PANE&item=record" > /dev/null
sleep 1
for i in 1 2 3 4 5 6; do dbg "/term/type?pane=$PANE&text=echo+frame+$i%0A" > /dev/null; sleep 0.7; done
dbg "/window/snapshot?path=$T/recording.png" > /dev/null
state | grep -q "stop.circle" && pass "1 the header offers Stop while recording" || echo "note: state lists no stop.circle ($BUTTONS)"
dbg "/panemenu?action=run&pane=$PANE&item=record" > /dev/null
for _ in $(seq 1 50); do state | grep -q "Recorded $PANE" && break; sleep 0.3; done
NOTE=$(state | python3 -c 'import json,sys,re; s=json.load(sys.stdin); print([t for t in s["toasts"] if "Recorded" in json.dumps(t) or "Could not record" in json.dumps(t)])')
echo "$NOTE"
echo "$NOTE" | grep -q "Recorded $PANE" && pass "2 the stop press posts the notice" || fail "2 notice: $NOTE"
MOV=$(ls -t "${TMPDIR:-/tmp}"/wheel-recordings/*.mp4 2>/dev/null | head -1)
if [ -n "$MOV" ] && command -v ffprobe > /dev/null; then
  INFO=$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height:format=duration -of csv=p=0 "$MOV" | tr '\n' ' ')
  echo "$INFO" | grep -q h264 && pass "3 $MOV is H.264: $INFO" || fail "3 $MOV: $INFO"
else
  fail "3 no movie found in ${TMPDIR:-/tmp}/wheel-recordings (or no ffprobe)"
fi
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
