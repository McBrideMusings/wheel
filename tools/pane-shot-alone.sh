#!/bin/bash
# Check `wheel pane shot` of panes no window draws. A throwaway wheeld holds two spaces: A, the one
# the hidden GPUI app's window shows, with a terminal; B, which no window shows, with a project
# plugin pane, an artifact web pane, a browser pane on a local page, an agent pane (the fake
# agent), a popped-out terminal and a terminal moved to the tray. The check
#   1. shoots A's terminal (the window's own drawing) and each pane of B (drawn alone in a window
#      that is never shown), and reads each PNG's size;
#   2. confirms `wheel client ls` and the terminals' sizes in `wheel status --json` are the same
#      before and after, and that the app logged each pane of B as drawn alone;
#   3. confirms `p999` is refused as `no pane p999`;
#   4. shows B in the window and goes back to A, then shoots B's web pane again: its view, open and
#      hidden behind A, renders its own page.
# SHOTS=<dir> keeps the PNGs.
#
#   tools/pane-shot-alone.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
#   default: clients/gpui/target/app/Wheel Dev.app (build it with `python3 clients/gpui/tools/build.py dev`)
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
T=${PT_DIR:-/private/tmp/claude/wheel/pane-shot-alone}
SHOTS=${SHOTS:-$T/shots}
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
mkdir -p "$T/support" "$T/logs" "$T/a" "$T/b/.wheel/plugins/alone/panes" "$SHOTS"
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
printf '<!doctype html><title>browser page</title><h1>ALONE BROWSER MARKER</h1><p>a file page in a browser pane no window shows</p>\n' > "$T/b/page.html"
printf '[plugin]\nid = "alone"\nversion = "0.1.0"\n\n[[pane]]\nid = "main"\ntitle = "Alone"\nscript = "panes/main.luau"\n' > "$T/b/.wheel/plugins/alone/wheel-plugin.toml"
printf 'return { init = function() return {} end, update = function() end, view = function() return ui.Column({ ui.Text("ALONE PLUGIN MARKER"), ui.Text("drawn with no window on its space") }) end }\n' > "$T/b/.wheel/plugins/alone/panes/main.luau"

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

SPACE_A=$(w space new --dir "$T/a")
SPACE_B=$(w space new --dir "$T/b")
TERM_A=$(w pane ls | awk -v s="$SPACE_A" '$1 == s {print $2; exit}')
PLUGIN_B=$(w pane ls | awk -v s="$SPACE_B" '$1 == s {print $2; exit}')
w pane kind "$TERM_A" terminal > /dev/null
w pane kind "$PLUGIN_B" plugin --plugin alone --plugin-pane main > /dev/null
TRAY_B=$(w pane split "$PLUGIN_B" right)
w pane kind "$TRAY_B" terminal > /dev/null
WEB_B=$(w pane split "$PLUGIN_B" down)
SITE=$(w artifact new site --space "$SPACE_B")
printf '<!doctype html><title>site</title><h1>ALONE WEB MARKER</h1><p>an artifact page no window shows</p>\n' > "$SITE/index.html"
w pane kind "$WEB_B" web --artifact site > /dev/null
BROWSER_B=$(w pane split "$WEB_B" right)
w pane kind "$BROWSER_B" browser --page "file://$T/b/page.html" > /dev/null
AGENT_B=$(w pane split "$BROWSER_B" down)
w pane start "$AGENT_B" agent --agent claude > "$T/start.txt" 2>&1
POP_B=$(w pane split "$AGENT_B" right)
w pane kind "$POP_B" terminal > /dev/null
w pane pop "$POP_B" > /dev/null
w pane background "$TRAY_B" > /dev/null
w term send "$TRAY_B" 'echo tray-$((6*7))' --enter > /dev/null 2>&1 || true
w term send "$POP_B" 'echo popped-$((6*7))' --enter > /dev/null 2>&1 || true
w term send "$TERM_A" 'echo shown-$((6*7))' --enter > /dev/null 2>&1 || true
echo "space A $SPACE_A: terminal $TERM_A; space B $SPACE_B: plugin $PLUGIN_B, tray terminal $TRAY_B, web $WEB_B, browser $BROWSER_B, agent $AGENT_B, popped terminal $POP_B"
w pane ls

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE_A" \
  "$APP/Contents/MacOS/Wheel" --space "$SPACE_A" > "$T/app.out" 2>&1 &
PIDS+=($!)

views() { w client ls 2>&1; }
sizes() { w status --json | python3 -c 'import json,sys
for t in sorted(json.load(sys.stdin).get("terms", []), key=lambda t: t["id"]): print(t["id"], t["cols"], t["rows"])'; }
for _ in $(seq 1 100); do
  views | grep -q "space $SPACE_A " && break
  sleep 0.2
done
# The window sizes A's term once it has drawn it and wheeld answered the attach.
AUTH="Authorization: Bearer $(cat "$T/support/token")"
for _ in $(seq 1 100); do
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" | python3 -c 'import json,sys
t = json.load(sys.stdin)["panes"][sys.argv[1]]["terminal"]
sys.exit(0 if t and t.get("sent_grids") else 1)' "$TERM_A" 2>/dev/null && break
  sleep 0.2
done
BEFORE_VIEWS=$(views)
BEFORE_SIZES=$(sizes)
echo "views before:"; echo "$BEFORE_VIEWS"
echo "terms before:"; echo "$BEFORE_SIZES"
[ -n "$BEFORE_VIEWS" ] && pass "0 the hidden window reports its view of space A" || fail "0 no window view reported"

png_size() { python3 -c 'import struct,sys
b = open(sys.argv[1], "rb").read(24)
assert b[:8] == b"\x89PNG\r\n\x1a\n"
print("%dx%d" % struct.unpack(">II", b[16:24]))' "$1" 2>/dev/null; }
shoot() { # pane name
  local out="$SHOTS/$2.png"
  local started=$(python3 -c 'import time; print(int(time.time() * 1000))')
  if msg=$(w pane shot "$1" "$out" 2>&1); then
    local took=$(( $(python3 -c 'import time; print(int(time.time() * 1000))') - started ))
    local size=$(png_size "$out")
    [ -n "$size" ] && pass "1 $2 ($1) shot: $size px in ${took} ms, $out" || fail "1 $2 ($1) wrote no PNG: $msg"
  else
    fail "1 $2 ($1) refused: $msg"
  fi
}
shoot "$TERM_A" shown-terminal
shoot "$PLUGIN_B" unshown-plugin
shoot "$TRAY_B" tray-terminal
shoot "$WEB_B" unshown-web
shoot "$BROWSER_B" unshown-browser
shoot "$AGENT_B" unshown-agent
shoot "$POP_B" popped-terminal

AFTER_VIEWS=$(views)
AFTER_SIZES=$(sizes)
echo "views after:"; echo "$AFTER_VIEWS"
echo "terms after:"; echo "$AFTER_SIZES"
[ "$BEFORE_VIEWS" = "$AFTER_VIEWS" ] && pass "2 wheel client ls lists the same windows and views before and after" || fail "2 the views changed"
[ "$BEFORE_SIZES" = "$AFTER_SIZES" ] && pass "2 no terminal changed size" || fail "2 a terminal changed size"
curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" | python3 -c 'import json,sys; print("\n".join(json.load(sys.stdin)["log"]))' > "$T/client.log"
for pane in "$PLUGIN_B" "$TRAY_B" "$WEB_B" "$BROWSER_B" "$AGENT_B" "$POP_B"; do
  grep -q "pane $pane: shot .* drawn alone, " "$T/client.log" && pass "2 the app drew $pane alone" || fail "2 the app log has no 'pane $pane: shot … drawn alone'"
  grep -q "pane $pane: drawn alone while still waiting" "$T/client.log" && fail "2 $pane did not finish loading: $(grep "pane $pane: drawn alone while" "$T/client.log")" || pass "2 $pane loaded before it was drawn"
done
grep -q "pane $TERM_A: shot .* drawn alone" "$T/client.log" && fail "2 the shown terminal was drawn alone" || pass "2 the shown terminal came from the window's own frame"

# 4. The window visits B and comes back: B's web view stays open, hidden behind A, and a shot of it
# is that view's own render, not a new view's.
curl -s -X POST -H "$AUTH" "http://127.0.0.1:$DEBUG/focus?space=$SPACE_B" > /dev/null
for _ in $(seq 1 100); do views | grep -q "space $SPACE_B " && break; sleep 0.2; done
for _ in $(seq 1 100); do
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" | python3 -c 'import json,sys
p = json.load(sys.stdin)["panes"].get(sys.argv[1]) or {}
sys.exit(0 if (p.get("bridge") or {}).get("page") or p.get("native") else 1)' "$WEB_B" 2>/dev/null && break
  sleep 0.2
done
curl -s -X POST -H "$AUTH" "http://127.0.0.1:$DEBUG/focus?space=$SPACE_A" > /dev/null
for _ in $(seq 1 100); do views | grep -q "space $SPACE_A " && break; sleep 0.2; done
shoot "$WEB_B" hidden-web
curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" | python3 -c 'import json,sys; print("\n".join(json.load(sys.stdin)["log"]))' > "$T/client.log"
[ "$(grep -c "pane $WEB_B: shot .* drawn alone, " "$T/client.log")" = 1 ] && pass "4 the hidden web view drew its own page, not a page drawn alone" || fail "4 $WEB_B was drawn alone again"

msg=$(w pane shot p999 "$SHOTS/p999.png" 2>&1) && fail "3 p999 was shot" || { echo "$msg" | grep -q "no pane p999" && pass "3 p999: $msg" || fail "3 p999: $msg"; }

echo "app log lines about shots:"; grep -E "pane p[0-9]+: (shot|drawn alone)" "$T/client.log" | tail -n 16
[ "$FAILS" -eq 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
