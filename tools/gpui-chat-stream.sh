#!/bin/bash
# Check wheel-622r: the Mac app's agent pane draws the reply as it streams in, before the turn ends.
# A throwaway wheeld running the fake agent and the hidden GPUI app (never shown, never focused) on its agent pane.
# The fake agent's "work gaps" turn sends its reply `The tests pass. Nothing else needs changing.` in three parts
# 2.5 s apart. The check polls the app's /state (the pane's `last_reply`) and wheeld's pane status every 0.25 s.
# Case 1: while wheeld still reads the pane `working`, the app holds part of the reply and not yet its end;
#         the window is snapshotted then ($T/partial.png).
# Case 2: once the turn ends (the pane reads `done` or `idle`), the app holds the whole reply ($T/whole.png).
#
#   tools/gpui-chat-stream.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
#   default: clients/gpui/target/app/Wheel Dev.app, else /Applications/Wheel Dev.app
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
[ -d "$APP" ] || APP="/Applications/Wheel Dev.app"
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/chat-stream}
WHOLE="The tests pass. Nothing else needs changing."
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
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$PANE" agent --agent claude > "$T/start.txt" 2>&1
echo "space $SPACE: agent pane $PANE"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$ROOT/tools/check-app.sh" "$T/home" "$APP" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# Prints "<wheeld's status of the pane>|<the app's last_reply of the pane>".
snap() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  w space ls > "$T/spaces.json" 2>/dev/null
  python3 - "$T/state.json" "$T/spaces.json" "$PANE" <<'PY'
import json, sys
def load(p):
    try: return json.load(open(p))
    except Exception: return {}
state, spaces, pane = load(sys.argv[1]), load(sys.argv[2]), sys.argv[3]
def status(v):
    if isinstance(v, dict):
        if v.get("id") == pane and v.get("node") == "pane": return (v.get("status") or {}).get("kind", "")
        for x in v.values():
            s = status(x)
            if s is not None: return s
    elif isinstance(v, list):
        for x in v:
            s = status(x)
            if s is not None: return s
    return None
reply = (state.get("panes", {}).get(pane) or {}).get("last_reply")
print("%s|%s" % (status(spaces) or "", reply or ""))
PY
}

for _ in $(seq 1 100); do IFS='|' read -r S R <<< "$(snap)"; [ "$S" = idle ] && break; sleep 0.2; done
w agent send "$PANE" "work gaps" --timeout 60 > "$T/send.out" 2>&1 &
PIDS+=($!)

# A finished turn leaves the pane `done` until someone looks at it, else `idle`.
ended() { [ "$1" = done ] || [ "$1" = idle ]; }
PARTIAL=
END=$((SECONDS + 45))
while [ $SECONDS -lt $END ]; do
  IFS='|' read -r S R <<< "$(snap)"
  if [ -z "$PARTIAL" ] && [ "$S" = working ] && [ -n "$R" ] && [ "$R" != "$WHOLE" ]; then
    PARTIAL=$R
    curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/partial.png" > /dev/null
  fi
  [ -n "$PARTIAL" ] && ended "$S" && break
  sleep 0.25
done
case "$WHOLE" in
  "$PARTIAL"*) [ -n "$PARTIAL" ] && pass "1 mid-turn the app holds part of the reply: \"$PARTIAL\"" || fail "1 the app held no partial reply while the pane worked" ;;
  *) fail "1 the app's mid-turn reply is not a start of the whole reply: \"$PARTIAL\"" ;;
esac
IFS='|' read -r S R <<< "$(snap)"
ended "$S" && [ "$R" = "$WHOLE" ] && pass "2 after the turn the app holds the whole reply" || fail "2 after the turn: status=$S reply=\"$R\""
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/whole.png" > /dev/null
echo "shots: $T/partial.png $T/whole.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
