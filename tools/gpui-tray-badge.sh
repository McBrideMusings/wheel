#!/bin/bash
# Check wheel-f6y5.4: the tray chip shows only while the space has a backgrounded pane, carries the
# orange badge only while a backgrounded pane needs the person, and a backgrounded agent that asks
# permission stays backgrounded. A throwaway wheeld running the fake agent, and the hidden GPUI app
# (never shown, never focused) on a space holding a terminal pane and an agent pane.
# Case 1: with nothing backgrounded there is no chip.
# Case 2: backgrounding the agent pane shows the chip, with no badge (case 5).
# Case 4: the backgrounded agent asks permission: the chip is badged, the space's tab marks it, and
# the pane stays backgrounded.
# Case 5: once the request is answered the badge goes, the chip stays.
# Case 6: backgrounding the pane again returns it to the grid and the chip goes.
#
#   tools/gpui-tray-badge.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/tray-badge}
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
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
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
TERM_PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
AGENT=$(w pane split "$TERM_PANE" right)
w pane start "$AGENT" agent --agent claude > "$T/start.txt" 2>&1
echo "space $SPACE: terminal $TERM_PANE, agent pane $AGENT"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# Prints the app's /state `tray` as one JSON line, or null before the app answers.
tray() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 -c 'import json,sys
try: print(json.dumps(json.load(open(sys.argv[1])).get("tray")))
except Exception: print("null")' "$T/state.json"
}
# Waits until the tray reads as python expression $1 (over `t`); prints the tray.
wait_tray() {
  local t
  for _ in $(seq 1 150); do
    t=$(tray)
    python3 -c 'import json,sys; t=json.loads(sys.argv[1]); sys.exit(0 if t is not None and ('"$1"') else 1)' "$t" 2>/dev/null && { echo "$t"; return 0; }
    sleep 0.2
  done
  echo "$t"
  return 1
}
site() { w pane ls | awk -v p="$1" '$2 == p {print $4; exit}'; }
shot() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/$1.png" > /dev/null; }

NONE=$(wait_tray 't["chip"] is None') && pass "1 with nothing backgrounded there is no chip" || fail "1 the tray reads $NONE"
shot chip-hidden

w pane background "$AGENT" > /dev/null
IDLE=$(wait_tray 't["chip"] is not None and t["badge"] is False and [r["pane"] for r in t["rows"]] == ["'"$AGENT"'"]') \
  && pass "2 backgrounding the agent pane shows the chip with no badge: $IDLE" || fail "2 the tray reads $IDLE"
shot chip-idle

w agent send "$AGENT" "permission" --timeout 60 > "$T/send.txt" 2> "$T/send.err" &
SEND=$!
PIDS+=($SEND)
w perm wait > "$T/perm.json" 2>&1
BADGED=$(wait_tray 't["badge"] is True') && pass "4 the backgrounded agent's permission request badges the chip: $BADGED" || fail "4 the tray reads $BADGED"
S=$(site "$AGENT")
[ "$S" = backgrounded ] && pass "4 the pane asking permission stays backgrounded" || fail "4 the pane's site is $S"
MARKS=$(python3 -c 'import json,sys; print(json.dumps(next(s["marks"] for s in json.load(open(sys.argv[1]))["spaces"] if s["id"] == sys.argv[2])))' "$T/state.json" "$SPACE")
case "$MARKS" in
  *needs_you*) pass "4 the space's tab marks the backgrounded agent: $MARKS" ;;
  *) fail "4 the space's tab marks $MARKS" ;;
esac
shot chip-badged

w perm answer "$AGENT" allow > "$T/answer.txt" 2>&1
CLEAR=$(wait_tray 't["badge"] is False and t["chip"] is not None') && pass "5 the answered request takes the badge away, the chip stays" || fail "5 the tray reads $CLEAR"
wait "$SEND" 2>/dev/null
grep -q "permission" "$T/send.txt" && pass "5 the agent's turn finished after the answer: $(tail -1 "$T/send.txt")" || fail "5 the agent replied $(cat "$T/send.txt" "$T/send.err")"

w pane background "$AGENT" > /dev/null
BACK=$(wait_tray 't["chip"] is None') && pass "6 the pane back in the grid takes the chip away" || fail "6 the tray reads $BACK"
S=$(site "$AGENT")
[ "$S" = grid ] && pass "6 the pane is in the grid" || fail "6 the pane's site is $S"

echo "shots: $T/chip-hidden.png $T/chip-idle.png $T/chip-badged.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
