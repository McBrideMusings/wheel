#!/bin/bash
# Check wheel-31lwz on the hidden GPUI app (never shown, never focused) against a throwaway wheeld:
# typed characters reach the focused pane's composer right after the keyboard was elsewhere, and
# the close-pane key answers "close this pane?" yes. The hidden window draws only when something
# asks it to, so a key that waits on a drawn frame to move the keyboard is lost here every time.
# click:     a click on the focused agent pane's body, then typing.
# switch:    focus moves to the other agent pane, then typing.
# dismissed: the close warning is answered no, then typing.
# close-key: Command-W on a terminal running a command asks; Command-W again closes the pane.
#
#   tools/gpui-composer-keys.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/composer-keys}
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
mkdir -p "$T/support" "$T/logs" "$T/proj" "$T/home"
# The agents never take a turn: a composer needs only an agent process that stays up.
printf '#!/bin/sh\nexec cat > /dev/null\n' > "$T/agent"
chmod +x "$T/agent"
printf '[agent.claude]\ncommand = "%s"\n' "$T/agent" > "$T/machine.toml"
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
post() { curl -s -m 10 -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
api() { curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG$1"; }
# state_is <python expression over `s` and `panes`>: wait up to 10 s for it to hold.
state_is() {
  for _ in $(seq 1 50); do
    api /state > "$T/state.json"
    python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); panes=s["panes"]; sys.exit(0 if eval(sys.argv[2]) else 1)' "$T/state.json" "$1" 2> /dev/null && return 0
    sleep 0.2
  done
  return 1
}
draft() { python3 -c 'import json,sys; print(repr(json.load(open(sys.argv[1]))["panes"].get(sys.argv[2], {}).get("draft")))' "$T/state.json" "$1"; }
holds() { # holds <name> <pane> <expected draft>
  if state_is "panes['$2'].get('draft') == '$3'"; then pass "$1: the composer holds '$3'"
  else fail "$1: the composer holds $(draft "$2"), wanted '$3'"; fi
}

SPACE=$(w space new --dir "$T/proj")
A=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$A" agent --agent claude > "$T/start.txt" 2>&1
B=$(w pane split "$A" right)
w pane start "$B" agent --agent claude >> "$T/start.txt" 2>&1

env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do api /state > /dev/null 2>&1 && break; sleep 0.2; done
state_is "panes['$A'].get('composer') and panes['$B'].get('composer')" || { fail "setup: the two agent panes never drew a composer"; exit 1; }
settle() { post "/window/snapshot?path=$T/settle.png" > /dev/null; sleep 0.3; }

post "/focus?pane=$A" > /dev/null
settle
post "/type?text=one" > /dev/null
holds setup "$A" one

post "/pane/click?pane=$A&at=body&then=two" > /dev/null
holds click "$A" onetwo

settle
post "/type?text=three&focus=$B" > /dev/null
holds switch "$B" three

settle
post "/pane/close?pane=$B" > /dev/null
if state_is 's["confirmation"]'; then
  settle
  post "/type?text=four&confirm=no" > /dev/null
  holds dismissed "$B" threefour
else
  fail "dismissed: closing an agent pane asked nothing"
fi

C=$(w pane run "$B" "sleep 600")
post "/focus?pane=$C" > /dev/null
settle
post "/key?keys=cmd%2Bw" > /dev/null
if state_is '(s["confirmation"] or {}).get("button") == "Close Pane"'; then
  pass "close-key: Command-W asks"
  post "/key?keys=cmd%2Bw" > /dev/null
  if state_is "not s['confirmation'] and '$C' not in panes"; then pass "close-key: Command-W again closes the pane"
  else fail "close-key: after the second Command-W the warning is $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["confirmation"] and "still open")' "$T/state.json") and the pane is still there"; fi
else
  fail "close-key: Command-W asked nothing"
fi

echo "$FAILS failed"
exit $((FAILS > 0))
