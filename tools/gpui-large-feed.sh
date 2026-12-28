#!/bin/bash
# Check wheel-pmf2.12: a GPUI plugin pane loads when its feed message is over 1 MiB. A throwaway wheeld with the
# `rows` fixture plugin (tools/fixtures/plugins/rows: 2,500 generated rows, about 1.3 MB of JSON) and the hidden GPUI
# app (never shown, never focused) driven through its debug server: the pane's drawn view must hold rows within
# seconds and the pane header must hold no "lost the connection" error.
#
#   tools/gpui-large-feed.sh [path to Wheel Dev.app]   # default clients/gpui/target/app/Wheel Dev.app; run after `clients/gpui/tools/build.py dev`
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
T=${LF_DIR:-/private/tmp/claude/wheel/large-feed}
WHEELD=$ROOT/target/debug/wheeld
WHEEL=$ROOT/target/debug/wheel
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
FAILS=0
cleanup() { for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done; sleep 0.5; for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done; }
trap cleanup EXIT
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/home/.wheel" "$T/plugins" "$T/proj"
for f in .zshenv .zprofile .zshrc .zlogin .bash_profile .bashrc .profile; do
  [ -e "$HOME/$f" ] && ln -s "$HOME/$f" "$T/home/$f"
done
ln -s "$ROOT/tools/fixtures/plugins/rows" "$T/plugins/rows"
: > "$T/machine.toml"


HOME="$T/home" "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane kind "$PANE" plugin --plugin rows --plugin-pane rows > /dev/null
WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" WHEEL_TOKEN_FILE="$T/support/token" \
  WHEEL_CLIENT_SPACE="$SPACE" \
  "$ROOT/tools/check-app.sh" "$T/home" "$APP" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do curl -s -H "Authorization: Bearer $(cat "$T/support/token")" "http://127.0.0.1:$DEBUG/state" > /dev/null 2>&1 && break; sleep 0.2; done

START=$(date +%s)
LOADED=no
for _ in $(seq 1 100); do
  curl -s -H "Authorization: Bearer $(cat "$T/support/token")" -X POST "http://127.0.0.1:$DEBUG/plugin?pane=$PANE&action=state" > "$T/pane.json" 2>/dev/null
  if python3 - "$T/pane.json" <<'PY'
import json, sys
try:
    text = open(sys.argv[1]).read()
    d = json.loads(text)
except Exception:
    sys.exit(1)
rows = [c for c in d.get('components', []) if c.get('type') == 'TableRow']
print('rows:', len(rows), 'error:', d.get('error'))
sys.exit(0 if rows and d.get('error') is None else 1)
PY
  then LOADED=yes; break; fi
  sleep 0.5
done
echo "pane loaded: $LOADED after $(( $(date +%s) - START ))s"
curl -s -H "Authorization: Bearer $(cat "$T/support/token")" "http://127.0.0.1:$DEBUG/state" > "$T/state.json"
BYTES=$(python3 -c 'import json, sys; d = json.load(open(sys.argv[1])); print(max([len(v) for k, v in d.get("feeds", {}).items() if k.startswith("rows.list")] or [0]))' "$T/pane.json")
echo "rows.list feed value held by the client: $BYTES bytes (the limit that dropped the socket: 1048576)"
[ "$BYTES" -gt 1048576 ] && pass "the feed value the pane holds is over 1 MiB" || fail "the feed value is $BYTES bytes, not over 1 MiB"
python3 - "$T/state.json" "$PANE" <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
print({k: v for k, v in s.items() if 'plugin' in k.lower() or 'error' in k.lower()})
PY
[ "$LOADED" = yes ] && pass "the Rows pane draws rows from the 1 MiB+ feed" || fail "the Rows pane drew no rows"
curl -s -H "Authorization: Bearer $(cat "$T/support/token")" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/pane.png" > /dev/null
echo "snapshot: $T/pane.png"
exit $FAILS
