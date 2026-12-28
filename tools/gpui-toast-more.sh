#!/bin/bash
# Check wheel-rxw0: past three notices the stack says how many more wait, and a hidden error is
# reachable without closing the others. A throwaway wheeld and the hidden GPUI app (never shown,
# never focused); notices come from `wheel notify`.
# Case 1: three notices show, nothing is counted.
# Case 2: two more (one an error) show as "+2 more · 1 error" over the three, in the error's red.
# Case 3: a click on the pill shows all five, the hidden error among them, and the pill reads Show fewer.
# Case 4: a second click folds them back to three and the count.
#
#   tools/gpui-toast-more.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui. With SHOTS_ONLY=1 it only posts five notices
#   and takes the shot (for a build without the count).
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/toast-more}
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

state() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 -c 'import json,sys
try:
    s = json.load(open(sys.argv[1]))
    print(json.dumps({"ids": [t["id"] for t in s["toasts"]], "hidden": s.get("toasts_hidden"), "all": s.get("toasts_all"), "frames": len(s["toast_frames"])}))
except Exception: print("null")' "$T/state.json"
}
# Waits until the state reads as python expression $1 (over `s`); prints it.
wait_state() {
  local s
  for _ in $(seq 1 150); do
    s=$(state)
    python3 -c 'import json,sys; s=json.loads(sys.argv[1]); sys.exit(0 if s is not None and ('"$1"') else 1)' "$s" 2>/dev/null && { echo "$s"; return 0; }
    sleep 0.2
  done
  echo "$s"
  return 1
}
shot() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/$1.png" > /dev/null; }

wait_state 'True' > /dev/null
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/size?w=900&h=560" > /dev/null
w notify --id a "Build finished in 41 s" > /dev/null
w notify --id b --level warning "Disk has 9 GB free" > /dev/null
w notify --id c "Agent w12 finished its turn" > /dev/null
THREE=$(wait_state 'len(s["ids"]) == 3 and s["frames"] == 3') && pass "1 three notices show with nothing counted: $THREE" || fail "1 the stack reads $THREE"

w notify --id d "Deploy staged" > /dev/null
w notify --id e --level error "wheeld refused pane_split: no such pane p7" > /dev/null
if [ "${SHOTS_ONLY:-}" = 1 ]; then
  wait_state 'len(s["ids"]) == 5' > /dev/null
  sleep 1
  shot five-before
  echo "shot: $T/five-before.png"
  exit 0
fi
MORE=$(wait_state 's["hidden"] is not None and s["hidden"]["label"] == "+2 more · 1 error" and s["hidden"]["level"] == "error" and s["frames"] == 4') \
  && pass "2 two more show as the pill over three notices: $MORE" || fail "2 the stack reads $MORE"
sleep 0.5
shot five-collapsed

curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/toast/more" > /dev/null
ALL=$(wait_state 's["all"] is True and s["frames"] == 6') && pass "3 the pill opens all five notices plus Show fewer: $ALL" || fail "3 the stack reads $ALL"
sleep 0.5
shot five-open

curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/toast/more" > /dev/null
BACK=$(wait_state 's["all"] is False and s["frames"] == 4') && pass "4 a second click folds them back: $BACK" || fail "4 the stack reads $BACK"

echo "shots: $T/five-collapsed.png $T/five-open.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
