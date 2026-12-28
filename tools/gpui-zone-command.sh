#!/bin/bash
# Check wheel-32cu.3 (ADR-0035): `[chat.footer] command` and `[chat.header] command` fill an agent
# pane's footer and header with the lines they print, ANSI colours kept, and the footer keeps
# `lines` lines whatever was printed, so the composer never moves.
# A throwaway wheeld running the fake agent, and the hidden GPUI app (never shown, never focused) on
# its agent pane. The project's wheel.toml runs $T/zone.py, which reads the JSON context on stdin
# and prints a coloured line naming the agent and its state, and a second line while $T/two exists.
# Case 1: the footer draws the command's line with its colours, and the header its line.
# Case 2: with lines = 2, the composer's rect is identical with one and with two lines printed.
# Case 3: a hand edit removing the command puts the built-in footer back.
#
#   tools/gpui-zone-command.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/zone-command}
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
cat > "$T/zone.py" <<'PY'
import json, os, sys
c = json.load(sys.stdin)
a = c["agent"]
print("\x1b[32m%s\x1b[0m \x1b[1;38;5;208m%s\x1b[0m in %s" % (a["name"], a["state"]["phase"], c["space"]["name"]))
if os.path.exists(os.path.join(os.path.dirname(__file__), "two")):
    print("\x1b[34mline two\x1b[0m home %s" % (c.get("home") or "-"))
PY
cat > "$T/proj/wheel.toml" <<EOF
[chat.footer]
command = "python3 $T/zone.py"
every = 1
lines = 2

[chat.header]
command = "printf '\\\\033[35mheader\\\\033[0m %s\\\\n' \$WHEEL_PANE"
EOF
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
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$PANE" agent --agent claude > "$T/start.txt" 2>&1
echo "space $SPACE: agent pane $PANE"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# Prints the pane's `zones` from the app's /state as one JSON line.
zones() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 - "$T/state.json" "$PANE" <<'PY'
import json, sys
try: s = json.load(open(sys.argv[1]))
except Exception: s = {}
print(json.dumps((s.get("panes", {}).get(sys.argv[2]) or {}).get("zones")))
PY
}
field() { python3 -c 'import json,sys; v=json.loads(sys.argv[1]); [v := (v or {}).get(k) if isinstance(v, dict) else None for k in sys.argv[2].split(".")]; print(json.dumps(v))' "$1" "$2"; }
# Waits until the footer prints $1 lines with the composer drawn; prints the zones.
wait_lines() {
  local z n
  for _ in $(seq 1 100); do
    z=$(zones)
    n=$(python3 -c 'import json,sys; v=json.loads(sys.argv[1]) or {}; f=v.get("footer") or {}; print(len(f.get("lines") or []) if v.get("composer") and f.get("rect") else -1)' "$z")
    [ "$n" = "$1" ] && { echo "$z"; return 0; }
    sleep 0.2
  done
  echo "$z"
  return 1
}

ONE=$(wait_lines 1) || fail "1 the footer never drew one line: $ONE"
echo "one line: $ONE"
LINE=$(field "$ONE" footer.lines)
COLOURED=$(field "$ONE" footer.coloured)
case "$LINE" in
  *"in proj"*) [ "$COLOURED" -ge 2 ] && pass "1 the footer draws the command's line with $COLOURED coloured runs: $LINE" || fail "1 the footer's line has $COLOURED coloured runs" ;;
  *) fail "1 the footer shows $LINE" ;;
esac
HEADER=$(field "$ONE" header.lines)
case "$HEADER" in
  *"header $PANE"*) pass "1 the header draws its command's line: $HEADER" ;;
  *) fail "1 the header shows $HEADER" ;;
esac
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/one.png" > /dev/null

touch "$T/two"
TWO=$(wait_lines 2) || fail "2 the footer never drew two lines: $TWO"
echo "two lines: $TWO"
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/two.png" > /dev/null
C1=$(field "$ONE" composer); C2=$(field "$TWO" composer)
F1=$(field "$ONE" footer.rect); F2=$(field "$TWO" footer.rect)
[ "$C1" = "$C2" ] && [ "$C1" != null ] && pass "2 the composer's rect is $C1 with one and with two lines printed" || fail "2 the composer moved: $C1 then $C2"
[ "$F1" = "$F2" ] && pass "2 the footer keeps its rect $F1" || fail "2 the footer's rect changed: $F1 then $F2"

# A hand edit the settings watch reports: the command is gone, the built-in footer is back.
printf '[chat.footer]\nitems = "context,directory"\n' > "$T/proj/wheel.toml"
GONE=null
for _ in $(seq 1 100); do
  GONE=$(field "$(zones)" footer)
  [ "$GONE" = null ] && break
  sleep 0.2
done
[ "$GONE" = null ] && pass "3 removing the command puts the built-in footer back" || fail "3 the footer still shows $GONE"
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/builtin.png" > /dev/null
echo "shots: $T/one.png $T/two.png $T/builtin.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
