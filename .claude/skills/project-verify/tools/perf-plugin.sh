#!/bin/bash
# What one event costs a plugin pane, in the hidden GPUI app (never shown, never focused) against a throwaway
# wheeld: the `rows` fixture plugin's pane (tools/fixtures/plugins/rows) over its 2,500 generated rows.
#   keystroke  five `set`s of the search field ("w" .. "wheel"), then one back to ""
#   press      five presses of a Button that changes the script's state
#   idle       a second with no event, before the others: what the pane draws on its own
# Each event prints the Luau `update` and `view` ms, the reconcile ms (the view into the tree GPUI draws), the nodes
# written, the whole `view` runs (renders) it took, and, in the second after it, the frames GPUI drew the pane in and the nodes and Table
# cells those frames built (GPUI builds the whole page on every frame it draws the pane).
#
#   perf-plugin.sh [app, default clients/gpui/target/app/Wheel Dev.app]
# Needs `cargo build -p wheeld -p wheel-cli -p wheel-commands` (the fixture's feed runs on the command backend).
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
set -u
ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PERF_PLUGIN_DIR:-/private/tmp/claude/wheel/perf-plugin}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/plugins" "$T/proj" "$T/home"
: > "$T/machine.toml"
ln -s "$ROOT/tools/fixtures/plugins/rows" "$T/plugins/rows"

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --usage-fixture "$NO_USAGE" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
dbg() { curl -s -G -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/plugin" --data-urlencode "pane=$PANE" "$@"; }

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane kind "$PANE" plugin --plugin rows --plugin-pane rows > /dev/null

# A HOME of its own: under the real one the app reads the paired servers and dials them.
env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$APP/Contents/MacOS/Wheel" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# Waits until the pane draws table rows, then names the search field and the button the events use.
for _ in $(seq 1 150); do
  dbg --data-urlencode action=state > "$T/state.json" 2>/dev/null
  python3 - "$T/state.json" > "$T/ids" 2>/dev/null <<'PY' && break
import json, sys
d = json.load(open(sys.argv[1]))
cs = d.get("components", [])
rows = [c for c in cs if c.get("type") == "TableRow"]
field = next((c for c in cs if c.get("type") == "TextField"), None)
if not rows or not field: sys.exit(1)
print(field["id"], len(rows), len(cs))
PY
  sleep 0.4
done
[ -s "$T/ids" ] || { echo "FAIL the rows pane drew no rows: $(head -c 400 "$T/state.json")"; exit 1; }
read -r FIELD ROWS COMPONENTS < "$T/ids"
echo "rows pane: $ROWS rows, $COMPONENTS components, search field $FIELD"
sleep 2

perf() { dbg --data-urlencode action=state | python3 -c 'import json,sys; d=json.load(sys.stdin); p=d["perf"]; rows=sum(c.get("type")=="TableRow" for c in d["components"]); print(p["renders"], p["frames"], p["built"], p["update_ms"], p["view_ms"], p["reconcile_ms"], p["nodes"], p["cells"], rows)'; }
# event <label> [dbg args...]: one event (none for idle), then a second for GPUI to draw it.
event() {
  local label=$1; shift
  read -r r0 f0 b0 _ _ _ _ c0 rows0 < <(perf)
  [ $# -gt 0 ] && dbg "$@" > /dev/null
  sleep 1
  read -r r1 f1 b1 u v c n c1 rows1 < <(perf)
  local frames=$((f1 - f0)) built=$((b1 - b0)) renders=$((r1 - r0)) added=$((rows1 > rows0 ? rows1 - rows0 : 0))
  printf '%-10s %-8s update %7.2f ms  view %7.2f ms  reconcile %7.2f ms  nodes %5d  rows %4d -> %4d  renders %d  frames %d  built %5d  cells %5d\n' "$label" "$EVENT" "$u" "$v" "$c" "$n" "$rows0" "$rows1" "$renders" "$frames" "$built" $((c1 - c0))
  # The limits project-perf's "plugin keystroke" scenario sets. A bound pane runs only the computations an event made
  # stale, so an event runs no whole `view`.
  # `nodes` is the last write's size, so with no event it is the first draw's, not the idle second's.
  # A row that comes back is a new node (clients/gpui/luau/tests/view_tree.rs), so each row the event adds is allowed one.
  local judged=$((n - added)); [ $# -eq 0 ] && judged=0
  if [ "$judged" -gt "$MAX_NODES" ] || [ "$frames" -gt "$MAX_FRAMES" ] || [ "$built" -gt "$MAX_BUILT" ] || [ "$renders" -gt "$MAX_RENDERS" ]; then
    echo "FAIL $label $EVENT: $n nodes for $added added rows (limit $MAX_NODES + $added), $frames frames (limit $MAX_FRAMES), $built built (limit $MAX_BUILT), $renders renders (limit $MAX_RENDERS)"; FAILS=$((FAILS + 1))
  fi
}
MAX_NODES=${PERF_MAX_NODES:-20}
MAX_FRAMES=${PERF_MAX_FRAMES:-8}
MAX_BUILT=${PERF_MAX_BUILT:-400}
MAX_RENDERS=${PERF_MAX_RENDERS:-0}
FAILS=0

EVENT=idle
event "-"

EVENT=keystroke
for text in w wh whe whee wheel ""; do
  event "\"$text\"" --data-urlencode action=set --data-urlencode "component=$FIELD" --data-urlencode "value=$text"
done
EVENT=press
BUTTON=${PERF_BUTTON:-}
if [ -z "$BUTTON" ]; then
  dbg --data-urlencode action=state > "$T/state.json"
  # The status box (a Button whose first Text is its count): it toggles the open-only filter, the script's own state,
  # and runs nothing outside the pane.
  BUTTON=$(python3 - "$T/state.json" <<'PY'
import json, sys
cs = json.load(open(sys.argv[1]))["components"]
for i, c in enumerate(cs):
    if c.get("type") != "Button": continue
    t = next((x.get("text", "") for x in cs[i + 1:i + 5] if x.get("type") == "Text"), "")
    if t.isdigit(): print(c["id"]); break
PY
)
  [ -n "$BUTTON" ] || { echo "FAIL no status box to press"; exit 1; }
fi
echo "button: $BUTTON"
for i in 1 2 3 4 5; do event "#$i" --data-urlencode action=press --data-urlencode "component=$BUTTON"; done
[ "$FAILS" -eq 0 ] && echo "ok   every event within $MAX_NODES nodes past the rows it adds, $MAX_FRAMES frames, $MAX_BUILT built and $MAX_RENDERS renders"
exit $((FAILS > 0))
