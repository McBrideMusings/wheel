#!/bin/bash
# The bottom row's connection stack and Settings › Connections: a throwaway wheeld, a server list of
# five hosts that cannot be reached, and the hidden GPUI app (never shown, never focused).
#   tools/gpui-connections.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/connections}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port); DEBUG=$(free_port); PIDS=(); FAILS=0
cleanup() { for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done; sleep 0.5; for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done; }
trap cleanup EXIT
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
rm -rf "$T"; mkdir -p "$T/support" "$T/logs" "$T/proj" "$T/home"
python3 - "$T/servers.json" <<'PY'
import json, sys
hosts = [{"id": f"h{i}", "label": name, "addresses": [{"route": "ssh", "url": f"ssh://nobody@127.0.0.1:{port}"}], "enabled": True}
         for i, (name, port) in enumerate([("dev", 1), ("agent", 1), ("studio", 1), ("tower", 1)])]
json.dump(hosts, open(sys.argv[1], "w"))
PY
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break; sleep 0.2; done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
SPACE=$(w space new --dir "$T/proj")
env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)
sleep 6
post() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
post "/window/snapshot?path=$T/row.png" > /dev/null
[ -s "$T/row.png" ] && pass "1 the window draws with five servers (row.png)" || fail "1 no snapshot"
post "/settings?action=open" > /dev/null
post "/settings?action=tab&tab=connections" > /dev/null
sleep 1
post "/window/snapshot?of=settings&path=$T/settings.png" | tee "$T/settings.reply"
[ -s "$T/settings.png" ] && pass "2 Settings › Connections (settings.png)" || fail "2 no snapshot"
curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json"
echo "failures: $FAILS"; exit $FAILS
