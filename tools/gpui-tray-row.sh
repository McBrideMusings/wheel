#!/bin/bash
# Check wheel-f6y5.11: a tray row closes the list only once wheeld has moved the pane. A throwaway
# wheeld and the hidden GPUI app (never shown, never focused) on a space with three terminals, two
# of them backgrounded.
# Case 1: a row for a pane already at the row's site (a grid pane sent to the grid) sends nothing
# and the list stays open.
# The move: a row for a backgrounded pane puts it in the grid, then the list closes and the chip
# stays for the other backgrounded pane.
# Not driven here: a refused move (wheeld refuses pane_set_site only for a pane it no longer has,
# which a check cannot arrange without racing the layout update).
#
#   tools/gpui-tray-row.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/tray-row}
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
mkdir -p "$T/support" "$T/logs" "$T/proj"
: > "$T/machine.toml"
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

SPACE=$(w space new --dir "$T/proj")
A=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
B=$(w pane split "$A" right)
C=$(w pane split "$B" down)
for pane in "$A" "$B" "$C"; do w pane kind "$pane" terminal > /dev/null; done
w pane background "$B" > /dev/null
w pane background "$C" > /dev/null
echo "space $SPACE: $A in the grid, $B and $C backgrounded"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

post() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
# Prints python expression $1 over the app's /state tray (`t`), or null before the app answers.
tray() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 -c 'import json,sys
try:
  t=json.load(open(sys.argv[1]))["tray"]; print(json.dumps(eval(sys.argv[2])))
except Exception: print("null")' "$T/state.json" "$1"
}
# Waits until python expression $1 over the tray is true; prints the tray.
wait_tray() {
  for _ in $(seq 1 150); do
    [ "$(tray "$1")" = true ] && { tray t; return 0; }
    sleep 0.2
  done
  tray t
  return 1
}
shot() { post "/window/snapshot?path=$T/$1.png" > /dev/null; }

ROWS=$(wait_tray '[r["pane"] for r in t["rows"]] == ["'"$B"'", "'"$C"'"]') && pass "the tray lists $B and $C" || fail "the tray reads $ROWS"
post "/tray/toggle" > /dev/null
OPEN=$(wait_tray 't["open"] is True') && pass "the chip's click opens the list" || fail "the list did not open: $OPEN"

# Case 1.
post "/tray/row?pane=$A&site=grid" > "$T/noop.json"
sleep 1
STILL=$(tray 't["open"] is True and t["moving"] is None')
[ "$STILL" = true ] && pass "1 a row for $A, already in the grid, leaves the list open and sends nothing" || fail "1 after a row for a grid pane the tray reads $(tray t)"
LOGGED=$(python3 -c 'import json,sys; print(any(l == sys.argv[2] for l in json.load(open(sys.argv[1]))["log"]))' "$T/state.json" "tray row $A: already grid, the list stays open")
[ "$LOGGED" = True ] && pass "1 the app logs: tray row $A: already grid, the list stays open" || fail "1 /state log has no line for the no-op row"
shot row-noop

# The move.
post "/tray/row?pane=$B&site=grid" > "$T/move.json"
python3 -c 'import json,sys; t=json.load(open(sys.argv[1])); sys.exit(0 if t["open"] is True and isinstance(t["moving"], int) else 1)' "$T/move.json" \
  && pass "the row for $B keeps the list open while wheeld moves it: $(cat "$T/move.json")" || fail "right after the row the tray reads $(cat "$T/move.json")"
MOVED=$(wait_tray 't["open"] is False and t["moving"] is None and [r["pane"] for r in t["rows"]] == ["'"$C"'"] and t["chip"] is not None') \
  && pass "wheeld moved $B: the list closed, the chip stays for $C" || fail "after the move the tray reads $MOVED"
SITE=$(w pane ls | awk -v p="$B" '$2 == p {print $4; exit}')
[ "$SITE" = grid ] && pass "$B is in the grid" || fail "$B is $SITE"
shot row-moved

echo "shots: $T/row-noop.png $T/row-moved.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
