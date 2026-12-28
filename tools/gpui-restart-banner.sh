#!/bin/bash
# An agent pane while its wheeld restarts: the banner under the header, the draft kept, Enter sending nothing, the footer
# showing no "no agent" text, then "Wheel server restarted" and the banner leaving. A throwaway wheeld running the fake agent, re-executed in
# place with `wheel restart`, and the hidden GPUI app (never shown, never focused). Snapshots go to $T/*.png.
#
#   tools/gpui-restart-banner.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/restart-banner}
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
git -C "$T/proj" init -q -b trunk && git -C "$T/proj" -c user.email=a@b.c -c user.name=n commit -q --allow-empty -m init
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
start_wheeld() {
  env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
    --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
  PIDS+=($!)
}
start_wheeld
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

state() { curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null; }
field() { python3 - "$T/state.json" "$1" <<'PY'
import json, sys
try: s = json.load(open(sys.argv[1]))
except Exception: s = {}
for k in sys.argv[2].split("."): s = (s or {}).get(k) if isinstance(s, dict) else None
print(s)
PY
}
shot() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/$1.png" > /dev/null; }
wait_for() { # wait_for <state field> <wanted value> <tries>
  for _ in $(seq 1 "$3"); do state; [ "$(field "$1")" = "$2" ] && return 0; sleep 0.1; done
  return 1
}
wait_for restart.phase Idle 100 || true
AGENT=$(python3 -c 'import json; print(json.load(open("'"$T"'/state.json"))["panes"]["'"$PANE"'"]["agent"])')
echo "agent $AGENT"
wait_for restart.phase Idle 100 && pass "1 no banner before a restart (phase $(field restart.phase))" || fail "1 phase $(field restart.phase)"
curl -s -H "$AUTH" -X POST --data "a draft typed before the restart" "http://127.0.0.1:$DEBUG/agent/draft?agent=$AGENT" > /dev/null
sleep 0.5
shot 1-before

# Re-execute wheeld in place: every client hears `stopping`, the agents exit and start again.
w restart > "$T/restart.txt" 2>&1 &
SEEN_PAUSED=0
for i in $(seq 1 200); do
  state
  P=$(field restart.phase)
  echo "$(date +%s.%N | cut -c1-14) $P paused=$(field restart.paused) height=$(field restart.height)" >> "$T/phases.txt"
  if [ "$P" = Restarting ]; then
    [ "$SEEN_PAUSED" = 0 ] && { shot 2-restarting; curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/key?keys=enter" > /dev/null; SEEN_PAUSED=1; }
    [ "$(field restart.paused)" = True ] && SEEN_PAUSED=2
  fi
  [ "$P" = Back ] && break
  sleep 0.05
done
[ "$SEEN_PAUSED" = 2 ] && pass "2 the banner was up and controls were paused (phases in $T/phases.txt)" || fail "2 never saw Restarting with paused"
state; shot 3-back
[ "$(field restart.paused)" = "False" ] && pass "3 controls act again (phase $(field restart.phase))" || fail "3 paused $(field restart.paused)"
wait_for restart.phase Idle 60 && pass "4 the banner left (phase $(field restart.phase))" || fail "4 phase $(field restart.phase)"
shot 4-after
echo "failures: $FAILS"
exit "$FAILS"
