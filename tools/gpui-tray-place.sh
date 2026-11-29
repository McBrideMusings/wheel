#!/bin/bash
# Check wheel-f6y5.9: the tray chip keeps one screen position. A throwaway wheeld and the hidden
# GPUI app (never shown, never focused) on a space holding two terminals side by side and a third
# backgrounded, so the chip shows.
# Case 3: at its default place the chip is centred on the grid's bottom edge in the window, and
# covers no pane header's buttons; on two columns it sits over the gap between them (the GPUI
# terminal draws no scrollbar).
# Case 2: opening and closing the sidebar leaves the chip where it is, at the default and after a
# drop near the bottom right; a chip near the left is held inside the grid while the sidebar is
# open and comes back when it closes.
# Case 1: a resize keeps the chip's distance from the window's right edge, and from the window's
# middle at the default.
#
#   tools/gpui-tray-place.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/tray-place}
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
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

SPACE=$(w space new "$T/proj")
LEFT=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
RIGHT=$(w pane split "$LEFT" right)
THIRD=$(w pane split "$RIGHT" down)
for pane in "$LEFT" "$RIGHT" "$THIRD"; do w pane kind "$pane" terminal > /dev/null; done
echo "space $SPACE: terminals $LEFT and $RIGHT, $THIRD to background"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

post() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
# Saves /state and /geometry, and prints a python expression's value over them (`s` state, `g`
# geometry, `chip` the chip rect or None), or null before the app answers.
read_state() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/geometry" > "$T/geometry.json" 2>/dev/null
  python3 -c 'import json,sys
try:
  s=json.load(open(sys.argv[1])); g=json.load(open(sys.argv[2])); chip=(s.get("tray") or {}).get("chip")
  print(json.dumps(eval(sys.argv[3])))
except Exception: print("null")' "$T/state.json" "$T/geometry.json" "$1"
}
# Waits until python expression $1 is true; prints expression $2 (default the chip).
wait_for() {
  for _ in $(seq 1 150); do
    [ "$(read_state "$1")" = true ] && { read_state "${2:-chip}"; return 0; }
    sleep 0.2
  done
  read_state "${2:-chip}"
  return 1
}
shot() { post "/window/snapshot?path=$T/$1.png" > /dev/null; }

w pane background "$THIRD" > /dev/null
START=$(wait_for 'chip is not None and [v.get("kind") for v in s["panes"].values()] == ["terminal", "terminal"]') && pass "the backgrounded pane shows the chip: $START" || fail "no chip: $START"
post "/window/size?w=1200&h=800" > /dev/null
wait_for 'g["viewport"] == [1200, 800] and chip is not None' > /dev/null || fail "the window did not take 1200x800"
shot place-default

# Case 3.
DEFAULT=$(read_state 'chip')
CENTRED=$(read_state 'abs(chip[0] + chip[2] / 2 - g["viewport"][0] / 2) < 0.5 and abs(chip[1] + chip[3] + 8 - (g["viewport"][1] - 36)) < 0.5')
[ "$CENTRED" = true ] && pass "3 the default chip $DEFAULT is centred on the grid's bottom edge" || fail "3 the default chip $DEFAULT is not centred on the bottom edge (window $(read_state 'g["viewport"]'))"
read_state 's["tray"]["place"] + ":" + s["tray"]["anchor"] + ":" + str(s["tray"]["offset"])' > "$T/place.txt"
grep -q '"down:middle:0' "$T/place.txt" && pass "3 the default place is $(cat "$T/place.txt")" || fail "3 the default place is $(cat "$T/place.txt")"
OVER=$(read_state '[ (p, b) for p, v in s["panes"].items() for b, r in (v.get("header_buttons") or {}).items()
  if (lambda f: f and chip[0] < f[0] + f[2] and f[0] < chip[0] + chip[2] and chip[1] < f[1] + f[3] and f[1] < chip[1] + chip[3])(r.get("frame") if isinstance(r, dict) else r) ]')
[ "$OVER" = "[]" ] && pass "3 the default chip covers no pane header button" || fail "3 the default chip covers header buttons $OVER"
# The GPUI terminal draws no scrollbar; on two columns the chip's centre sits in the gap between them.
GAP_AT=$(read_state 'sorted([v["frame"] for v in s["panes"].values()])')
IN_GAP=$(read_state '(lambda f: f[0][0] + f[0][2] <= chip[0] + chip[2] / 2 <= f[1][0])(sorted([v["frame"] for v in s["panes"].values()]))')
[ "$IN_GAP" = true ] && pass "3 the default chip is centred on the gap between the two terminals $GAP_AT" || fail "3 the default chip $DEFAULT is not over the gap between $GAP_AT"

# Case 2 at the default.
post "/sidebar?open=true" > /dev/null
OPEN=$(wait_for 's["sidebar"]["shown"] is True' 'chip')
shot place-default-sidebar
[ "$OPEN" = "$DEFAULT" ] && pass "2 opening the sidebar leaves the default chip at $OPEN" || fail "2 with the sidebar open the chip moved from $DEFAULT to $OPEN"
post "/sidebar?open=false" > /dev/null
CLOSED=$(wait_for 's["sidebar"]["shown"] is False' 'chip')
[ "$CLOSED" = "$DEFAULT" ] && pass "2 closing it leaves the chip at $CLOSED" || fail "2 with the sidebar closed the chip moved from $DEFAULT to $CLOSED"

# Case 1 at the default: a wider window keeps it centred.
post "/window/size?w=1400&h=800" > /dev/null
WIDE=$(wait_for 'g["viewport"][0] == 1400' 'chip[0] + chip[2] / 2 - g["viewport"][0] / 2')
[ "$WIDE" = "0.0" ] && pass "1 a 1400 pt window keeps the default chip on the window's middle" || fail "1 at 1400 pt the chip is $WIDE pt from the middle"
post "/window/size?w=1200&h=800" > /dev/null
wait_for 'g["viewport"][0] == 1200' > /dev/null

# A drop near the bottom right: anchored to the window's right edge.
DROP=$(post "/tray/drop?x=1080&y=740")
echo "drop at 1080,740: $DROP"
RIGHT_GAP=$(wait_for 's["tray"]["anchor"] == "end"' 'g["viewport"][0] - chip[0]')
[ "$(read_state 's["tray"]["place"]')" = '"down"' ] && pass "a drop near the bottom right pins the chip to the bottom edge, from the end: $(read_state 's["tray"]')" || fail "the drop placed $(read_state 's["tray"]')"
DROPPED=$(read_state 'chip')
shot place-dropped
post "/sidebar?open=true" > /dev/null
OPEN=$(wait_for 's["sidebar"]["shown"] is True' 'chip')
shot place-dropped-sidebar
[ "$OPEN" = "$DROPPED" ] && pass "2 opening the sidebar leaves the dropped chip at $OPEN" || fail "2 with the sidebar open the dropped chip moved from $DROPPED to $OPEN"
post "/sidebar?open=false" > /dev/null
CLOSED=$(wait_for 's["sidebar"]["shown"] is False' 'chip')
[ "$CLOSED" = "$DROPPED" ] && pass "2 closing it leaves the dropped chip at $CLOSED" || fail "2 the dropped chip moved from $DROPPED to $CLOSED"

# Case 1: a resize keeps its distance from the window's right edge.
post "/window/size?w=1500&h=900" > /dev/null
GAP=$(wait_for 'g["viewport"] == [1500, 900]' 'g["viewport"][0] - chip[0]')
shot place-dropped-resized
[ "$GAP" = "$RIGHT_GAP" ] && pass "1 at 1500x900 the chip stays $GAP pt from the window's right edge" || fail "1 at 1500x900 the chip is $GAP pt from the right edge, was $RIGHT_GAP"
BOTTOM=$(read_state 'g["viewport"][1] - 36 - 8 - (chip[1] + chip[3])')
[ "$BOTTOM" = "0.0" ] && pass "1 and stays on the bottom edge" || fail "1 the chip is $BOTTOM pt off the bottom edge"
post "/window/size?w=1200&h=800" > /dev/null
wait_for 'g["viewport"][0] == 1200' > /dev/null

# Case 2 near the left: held in the grid while the sidebar is open, back where it was after.
post "/tray/drop?x=80&y=740" > /dev/null
LEFTCHIP=$(wait_for 's["tray"]["anchor"] == "start"' 'chip')
post "/sidebar?open=true" > /dev/null
HELD=$(wait_for 's["sidebar"]["shown"] is True' 'chip[0] >= s["sidebar"]["frame"][0] + s["sidebar"]["frame"][2]')
shot place-left-sidebar
[ "$HELD" = true ] && pass "2 with the sidebar open a chip near the left stays in the grid: $(read_state 'chip')" || fail "2 the chip $(read_state 'chip') sits over the sidebar $(read_state 's["sidebar"]["frame"]')"
post "/sidebar?open=false" > /dev/null
BACK=$(wait_for 's["sidebar"]["shown"] is False' 'chip')
[ "$BACK" = "$LEFTCHIP" ] && pass "2 closing the sidebar puts it back at $BACK" || fail "2 after the sidebar closed the chip is at $BACK, was $LEFTCHIP"

echo "shots: $T/place-default.png $T/place-default-sidebar.png $T/place-dropped.png $T/place-dropped-sidebar.png $T/place-dropped-resized.png $T/place-left-sidebar.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
