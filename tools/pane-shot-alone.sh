#!/bin/bash
# Check `wheel pane shot` and the page commands on panes no window draws. A throwaway wheeld holds three spaces: A, the one
# the hidden GPUI app's window shows, with a terminal; B, which no window shows, with a project
# plugin pane (whose two WebViews never open a page: a missing artifact and a refused address), a
# plugin pane whose WebView shows a local http page, an artifact web pane, a browser
# pane on a local page, an agent pane (the fake agent), a popped-out terminal and a terminal moved
# to the tray; C, which no window shows either, with one plugin pane whose WebView has no height. The check
#   1. shoots A's terminal (the window's own drawing) and each pane of B (drawn alone in a window
#      nobody sees), and reads each PNG's size;
#   2. confirms `wheel client ls` and the terminals' sizes in `wheel status --json` are the same
#      before and after, and that the app logged each pane of B as drawn alone and loaded, not
#      shot while still waiting;
#   3. confirms `p999` is refused as `no pane p999`;
#   4. shows B in the window, shoots the WebView plugin pane there (its page must be in the shot),
#      goes back to A, then shoots B's web pane again: its view, open and hidden behind A, renders
#      its own page;
#   5. counts the WebView plugin pane's colours: the page's background (0,192,128) must fill part
#      of the shot, and the canvas a requestAnimationFrame paints (192,0,128) must show, so the page
#      drawn alone loaded, ran its script and was drawn into the shot;
#   6. shoots space C's one pane, a plugin pane whose Column holds a line of text above a WebView
#      with no `height` on a page of one colour (0,128,192): that colour must run from under the
#      text to the pane's bottom edge, over three quarters of a pane more than 500 points tall.
#   7. drives two more browser panes in B with `pane eval|where|dom|observe|click|type|key|scroll|
#      record`, one in B's grid and one moved to the tray, while no window shows them, and reads B's
#      plugin pane with `observe`: one unseen page per pane answers every command, its timers run,
#      a click lands once, and the views and terminal sizes stay as they were;
#   8. after the window has shown B, clicks again: the window's own page answers and the unseen
#      one is closed;
#   9. pairs the app with a second throwaway wheeld no window of it ever shows, then shoots a
#      terminal and a browser pane there and reads that page: the app offers to draw once per
#      wheeld, with or without a window on it;
#  10. watches `wheel pane feed` of panes no window shows, on both wheelds: a JPEG arrives from a
#      terminal, a plugin pane and a browser pane drawn alone, input to the browser's feed lands in
#      its page, and `app` on the wheeld with no window is refused. A terminal and a browser pane the
#      window shows stay fed by the window, with no page drawn alone for either.
#  11. the app reaches the first wheeld through `older-wheeld-proxy.py`, as to one a build behind: its
#      window raises "The server was updated" with Restart Server, and no picture or feed of a pane
#      drawn alone holds it (the lower right corner of a terminal and of a filled WebView stays flat,
#      plain and `--full`).
# The app runs under a scratch HOME, where it keeps the paired credential in a file.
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
PAGE_PORT=$(free_port)
B_LOCAL=$(free_port)
B_REMOTE=$(free_port)
OLDER=$(free_port)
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
mkdir -p "$T/support" "$T/logs" "$T/a" "$T/b/.wheel/plugins/alone/panes" "$T/site" "$SHOTS"
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
# B's folder is its own project, whatever wheel.toml a folder above it holds.
: > "$T/b/wheel.toml"
printf '<!doctype html><title>browser page</title><h1>ALONE BROWSER MARKER</h1><p>a file page in a browser pane no window shows</p>\n' > "$T/b/page.html"
printf '[plugin]\nid = "alone"\nversion = "0.1.0"\n\n[[pane]]\nid = "main"\ntitle = "Alone"\nscript = "panes/main.luau"\n\n[[pane]]\nid = "web"\ntitle = "Alone web"\nscript = "panes/web.luau"\n\n[[pane]]\nid = "fill"\ntitle = "Alone fill"\nscript = "panes/fill.luau"\n' > "$T/b/.wheel/plugins/alone/wheel-plugin.toml"
printf 'return { init = function() return {} end, update = function() end, view = function() return ui.WebView({ url = "http://127.0.0.1:%s/", height = 400, modifiers = { { frame = { maxWidth = "infinity" } } } }) end }\n' "$PAGE_PORT" > "$T/b/.wheel/plugins/alone/panes/web.luau"
# One colour fills the page; a canvas a requestAnimationFrame paints covers its left half.
cat > "$T/site/index.html" <<'HTML'
<!doctype html><title>embedded page</title>
<style>html, body { margin: 0; height: 100%; background: rgb(0, 192, 128); } canvas { position: fixed; left: 0; top: 0; width: 50%; height: 100%; }</style>
<canvas id="c" width="64" height="64"></canvas>
<script>requestAnimationFrame(() => { const g = document.getElementById("c").getContext("2d"); g.fillStyle = "rgb(192, 0, 128)"; g.fillRect(0, 0, 64, 64); });</script>
HTML
printf '<!doctype html><title>fill</title><style>html, body { margin: 0; height: 100%%; background: rgb(0, 128, 192); }</style>\n' > "$T/site/fill.html"
printf 'return { init = function() return {} end, update = function() end, view = function() return ui.Column({ ui.Text("FILL CONTROL"), ui.WebView({ url = "http://127.0.0.1:%s/fill.html" }) }) end }\n' "$PAGE_PORT" > "$T/b/.wheel/plugins/alone/panes/fill.luau"
python3 -m http.server "$PAGE_PORT" --bind 127.0.0.1 --directory "$T/site" > "$T/site.out" 2>&1 &
PIDS+=($!)
printf 'return { init = function() return {} end, update = function() end, view = function() return ui.Column({ ui.Row({ ui.WebView({ artifact = "no-such-artifact", height = 40 }), ui.WebView({ url = "http://127.0.0.1:1/", height = 40 }) }), ui.Text("ALONE PLUGIN MARKER"), ui.Text("drawn with no window on its space") }) end }\n' > "$T/b/.wheel/plugins/alone/panes/main.luau"

printf '{"accounts":[]}\n' > "$T/usage.json"
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --usage-fixture "$T/usage.json" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

SPACE_A=$(w space new --dir "$T/a")
SPACE_B=$(w space new --dir "$T/b")
SPACE_C=$(w space new --dir "$T/b")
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
WEBVIEW_B=$(w pane split "$PLUGIN_B" down)
w pane kind "$WEBVIEW_B" plugin --plugin alone --plugin-pane web > /dev/null
FILL_C=$(w pane ls | awk -v s="$SPACE_C" '$1 == s {print $2; exit}')
w pane kind "$FILL_C" plugin --plugin alone --plugin-pane fill > /dev/null
AGENT_B=$(w pane split "$BROWSER_B" down)
w pane start "$AGENT_B" agent --agent claude > "$T/start.txt" 2>&1
POP_B=$(w pane split "$AGENT_B" right)
w pane kind "$POP_B" terminal > /dev/null
w pane pop "$POP_B" > /dev/null
w pane background "$TRAY_B" > /dev/null
w term send "$TRAY_B" 'echo tray-$((6*7))' --enter > /dev/null 2>&1 || true
w term send "$POP_B" 'echo popped-$((6*7))' --enter > /dev/null 2>&1 || true
w term send "$TERM_A" 'echo shown-$((6*7))' --enter > /dev/null 2>&1 || true
cat > "$T/b/form.html" <<'HTML'
<!doctype html><title>form</title><input aria-label="Name" id="f"><button onclick="window.n = (window.n || 0) + 1">Go</button>
<div style="height: 3000px; background: repeating-linear-gradient(#0080c0 0 20px, #fff 20px 40px)"></div><script>setInterval(() => window.ticks = (window.ticks || 0) + 1, 50)</script>
HTML
FORM_B=$(w pane split "$WEBVIEW_B" right)
w pane kind "$FORM_B" browser --page "file://$T/b/form.html" > /dev/null
TRAY_FORM_B=$(w pane split "$FORM_B" down)
w pane kind "$TRAY_FORM_B" browser --page "file://$T/b/form.html" > /dev/null
w pane background "$TRAY_FORM_B" > /dev/null
echo "space C $SPACE_C: plugin with a filling WebView $FILL_C; space A $SPACE_A: terminal $TERM_A; space B $SPACE_B: plugin $PLUGIN_B, plugin with a WebView $WEBVIEW_B, tray terminal $TRAY_B, web $WEB_B, browser $BROWSER_B, agent $AGENT_B, popped terminal $POP_B"
w pane ls

python3 "$ROOT/tools/older-wheeld-proxy.py" "$OLDER" "$PORT" > "$T/proxy.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do nc -z 127.0.0.1 "$OLDER" > /dev/null 2>&1 && break; sleep 0.1; done
mkdir -p "$T/home"
env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$OLDER/ws" \
  WHEEL_SERVER_STOP="touch '$T/server.stop'" WHEEL_SERVER_START="touch '$T/server.start'" \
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
notice() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" | python3 -c 'import json,sys
sys.exit(0 if any(t["id"] == "server-update" and "Restart Server" in t["actions"] for t in json.load(sys.stdin)["toasts"]) else 1)'
}
for _ in $(seq 1 50); do notice && break; sleep 0.2; done
notice && pass "11 the window over a wheeld a build behind raises its notice with Restart Server" || fail "11 the window raised no server-update notice"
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
shoot "$WEBVIEW_B" unshown-plugin-webview
shoot "$TRAY_B" tray-terminal
shoot "$WEB_B" unshown-web
shoot "$BROWSER_B" unshown-browser
shoot "$AGENT_B" unshown-agent
shoot "$POP_B" popped-terminal
shoot "$FILL_C" unshown-plugin-fill

AFTER_VIEWS=$(views)
AFTER_SIZES=$(sizes)
echo "views after:"; echo "$AFTER_VIEWS"
echo "terms after:"; echo "$AFTER_SIZES"
[ "$BEFORE_VIEWS" = "$AFTER_VIEWS" ] && pass "2 wheel client ls lists the same windows and views before and after" || fail "2 the views changed"
[ "$BEFORE_SIZES" = "$AFTER_SIZES" ] && pass "2 no terminal changed size" || fail "2 a terminal changed size"
for pane in "$PLUGIN_B" "$WEBVIEW_B" "$FILL_C" "$TRAY_B" "$WEB_B" "$BROWSER_B" "$AGENT_B" "$POP_B"; do
  grep -q "pane $pane: shot .* drawn alone, " "$T/app.out" && pass "2 the app drew $pane alone" || fail "2 the app log has no 'pane $pane: shot … drawn alone'"
  grep -q "pane $pane: drawn alone while still waiting" "$T/app.out" && fail "2 $pane did not finish loading: $(grep "pane $pane: drawn alone while" "$T/app.out")" || pass "2 $pane loaded before it was drawn"
done
grep -q "pane $TERM_A: shot .* drawn alone" "$T/app.out" && fail "2 the shown terminal was drawn alone" || pass "2 the shown terminal came from the window's own frame"

# 7. The page commands on panes no window shows.
element() { # pane role
  w pane observe "$1" 2>/dev/null | python3 -c 'import json,sys
print(next((e["id"] for e in json.load(sys.stdin)["elements"] if e["role"] == sys.argv[1]), ""))' "$2"
}
says() { # name want pane-command...
  local name=$1 want=$2; shift 2
  local got; got=$(w pane "$@" 2>&1)
  case "$got" in *"$want"*) pass "7 $name";; *) fail "7 $name: wanted $want, got $got";; esac
}
for pane in "$FORM_B" "$TRAY_FORM_B"; do
  says "$pane eval" '"form"' eval "$pane" 'document.title'
  says "$pane reads visible" '"visible"' eval "$pane" 'document.visibilityState'
  says "$pane where" "form.html" where "$pane"
  says "$pane dom" "<button" dom "$pane" button
  BEFORE=$(w pane eval "$pane" 'window.ticks || 0'); sleep 0.5; AFTER=$(w pane eval "$pane" 'window.ticks || 0')
  [ "${AFTER:-0}" -gt "${BEFORE:-0}" ] 2>/dev/null && pass "7 $pane timers run ($BEFORE to $AFTER)" || fail "7 $pane timers stopped ($BEFORE to $AFTER)"
  BUTTON=$(element "$pane" button)
  says "$pane click" "clicked" click "$pane" "$BUTTON"
  says "$pane the click landed once" "1" eval "$pane" 'window.n'
  FIELD=$(element "$pane" textbox)
  [ -n "$FIELD" ] || FIELD=$(element "$pane" field)
  says "$pane type" "typed" type "$pane" "$FIELD" abc
  says "$pane the field holds the text" '"abc"' eval "$pane" 'document.getElementById("f").value'
  says "$pane key" "pressed" key "$pane" Backspace --element "$(element "$pane" textbox)"
  says "$pane scroll" "scrolled" scroll "$pane" 0,200
  says "$pane record" "$SHOTS" record "$pane" "$SHOTS/record-$pane.mp4" --seconds 1
done
says "$PLUGIN_B observes its plugin's view" "ALONE PLUGIN MARKER" observe "$PLUGIN_B"
[ "$BEFORE_VIEWS" = "$(views)" ] && pass "7 the views are unchanged" || fail "7 the views changed"
[ "$BEFORE_SIZES" = "$(sizes)" ] && pass "7 no terminal changed size" || fail "7 a terminal changed size"
for pane in "$FORM_B" "$TRAY_FORM_B" "$PLUGIN_B"; do
  opened=$(grep -c "pane $pane: kept-$pane drawn alone" "$T/app.out")
  [ "$opened" = 1 ] && pass "7 one unseen page answered every command of $pane" || fail "7 $pane had $opened unseen pages"
done

# 11. No notice in a picture of a pane drawn alone.
flat() { # name png
  local got
  if got=$(python3 "$ROOT/tools/png-corner.py" "$2" 2>&1); then pass "11 $1 holds no notice: $got"; else fail "11 $1 has something over its corner: $got ($2)"; fi
}
flat "a tray terminal's shot" "$SHOTS/tray-terminal.png"
flat "a filled WebView's shot" "$SHOTS/unshown-plugin-fill.png"
for pane in "$TRAY_B" "$FILL_C"; do
  if msg=$(w pane shot "$pane" "$SHOTS/full-$pane.png" --full 2>&1); then flat "$pane's --full shot" "$SHOTS/full-$pane.png"; else fail "11 $pane --full refused: $msg"; fi
done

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
# While the window shows B, the WebView plugin pane's shot is the window's cut with its web view's page drawn in.
for _ in $(seq 1 100); do
  curl -s -G -X POST -H "$AUTH" "http://127.0.0.1:$DEBUG/plugin" --data-urlencode "pane=$WEBVIEW_B" --data-urlencode action=state | python3 -c 'import json,sys
e = [e for e in json.load(sys.stdin).get("embeds", []) if e.get("component") == "WebView"]
sys.exit(0 if e and ((e[0].get("slot") or {}).get("loads") or []) else 1)' 2>/dev/null && break
  sleep 0.2
done
shoot "$WEBVIEW_B" shown-plugin-webview
if [ -f "$SHOTS/shown-plugin-webview.png" ]; then
  SHOWN=$(python3 "$ROOT/tools/png-colours.py" "$SHOTS/shown-plugin-webview.png" 0,192,128 | awk '{print $2}')
  [ "$SHOWN" -gt 1000 ] && pass "4 the shown WebView's page is in its shot ($SHOWN px)" || fail "4 the shown WebView's page is not in its shot ($SHOWN px of its background)"
fi
curl -s -X POST -H "$AUTH" "http://127.0.0.1:$DEBUG/focus?space=$SPACE_A" > /dev/null
for _ in $(seq 1 100); do views | grep -q "space $SPACE_A " && break; sleep 0.2; done
shoot "$WEB_B" hidden-web
[ "$(grep -c "pane $WEB_B: shot .* drawn alone, " "$T/app.out")" = 1 ] && pass "4 the hidden web view drew its own page, not a page drawn alone" || fail "4 $WEB_B was drawn alone again"

# 8. B's views are open now, hidden behind A: they answer, and the unseen page goes.
says_8() { local got; got=$(w pane "$@" 2>&1); echo "$got"; }
BUTTON=$(element "$FORM_B" button)
says_8 click "$FORM_B" "$BUTTON" | grep -q clicked && pass "8 click on the hidden window's page" || fail "8 click on the hidden window's page"
[ "$(w pane eval "$FORM_B" 'window.n')" = 1 ] && pass "8 the window's own page answered (one click, not the unseen page's two)" || fail "8 the click did not reach the window's own page"
grep -q "pane $FORM_B: its unseen page is closed" "$T/app.out" && pass "8 the unseen page closed" || fail "8 the unseen page stayed open"

# 5. The WebView's page is in the shot: its background and the canvas its animation frame painted.
if [ -f "$SHOTS/unshown-plugin-webview.png" ]; then
  COLOURS=$(python3 "$ROOT/tools/png-colours.py" "$SHOTS/unshown-plugin-webview.png" 0,192,128 192,0,128 255,255,255)
  echo "WebView shot colours (count of total):"; echo "$COLOURS"
  count() { echo "$COLOURS" | awk -v c="$1" '$1 == c {print $2}'; }
  [ "$(count 0,192,128)" -gt 1000 ] && pass "5 the WebView's page background is in the shot ($(count 0,192,128) px)" || fail "5 the WebView's page is not in the shot: $(count 0,192,128) px of its background, $(count 255,255,255) px white"
  [ "$(count 192,0,128)" -gt 100 ] && pass "5 the page's requestAnimationFrame ran and its canvas is in the shot ($(count 192,0,128) px)" || fail "5 the page's requestAnimationFrame canvas is not in the shot: $(count 192,0,128) px"
  grep -q '"GET / ' "$T/site.out" && pass "5 the WebView fetched its page" || fail "5 the page server logged no GET /"
else
  fail "5 no WebView shot to read"
fi

# 6. A WebView with no height takes the height the Column leaves it: its page's colour runs from
# under the text to the pane's bottom edge, over three quarters of a pane more than 500 points tall.
if [ -f "$SHOTS/unshown-plugin-fill.png" ]; then
  read -r _ _ FIRST LAST _ HEIGHT _ WIDTH <<< "$(python3 "$ROOT/tools/png-colours.py" --rows "$SHOTS/unshown-plugin-fill.png" 0,128,192)"
  PANE=$(grep -o "pane $FILL_C: shot [0-9]* drawn alone at [0-9.]*x[0-9.]*" "$T/app.out" | tail -n 1 | awk '{print $NF}')
  echo "fill shot: ${WIDTH}x${HEIGHT} px, page colour on rows $FIRST..$LAST, pane ${PANE:-?} points"
  python3 - "$FIRST" "$LAST" "$HEIGHT" "$WIDTH" "${PANE:-0x0}" <<'PY'
import sys
first, last, height, width = (int(v) for v in sys.argv[1:5])
pane_h = float(sys.argv[5].split("x")[1])
# The shot is the page's body, under the pane's title row: in a pane over 500 points tall, a
# 320-point band covers well under three quarters of it.
span = (last - first + 1) / height if first >= 0 else 0
print("page colour on %.0f%% of the shot's rows, %d px from its bottom edge; pane %.0f points tall" % (100 * span, height - 1 - last, pane_h))
sys.exit(0 if pane_h > 500 and span > 0.75 and height - 1 - last < 0.06 * height else 1)
PY
  [ $? -eq 0 ] && pass "6 the WebView with no height fills the pane below the text" || fail "6 the WebView with no height does not fill the pane"
else
  fail "6 no fill shot to read"
fi

msg=$(w pane shot p999 "$SHOTS/p999.png" 2>&1) && fail "3 p999 was shot" || { echo "$msg" | grep -q "no pane p999" && pass "3 p999: $msg" || fail "3 p999: $msg"; }

# 9. A wheeld no window shows.
mkdir -p "$T/other/support" "$T/other/logs" "$T/other/dir"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$B_REMOTE" > "$T/other/machine.toml"
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --usage-fixture "$T/usage.json" --listen "127.0.0.1:$B_LOCAL" --support-dir "$T/other/support" --machine-file "$T/other/machine.toml" \
  --log-dir "$T/other/logs" --cli "$WHEEL" > "$T/other/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/other/support/token" ] && nc -z 127.0.0.1 "$B_LOCAL" > /dev/null 2>&1 && nc -z 127.0.0.1 "$B_REMOTE" > /dev/null 2>&1 && break
  sleep 0.2
done
o() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$B_LOCAL/ws" --token-file "$T/other/support/token" "$@"; }
OTHER=$(o space new --dir "$T/other/dir")
OTHER_TERM=$(o pane ls | awk -v s="$OTHER" '$1 == s {print $2; exit}')
o pane kind "$OTHER_TERM" terminal > /dev/null
OTHER_WEB=$(o pane split "$OTHER_TERM" right)
printf '<!doctype html><title>other</title><h1>NO WINDOW MARKER</h1>\n' > "$T/site/other.html"
o pane kind "$OTHER_WEB" browser --page "http://127.0.0.1:$PAGE_PORT/other.html" > /dev/null
PAIRED=$(curl -s -X POST -H "$AUTH" --data-binary "$(o remote pair --address 127.0.0.1)" "http://127.0.0.1:$DEBUG/servers/pair?name=shot-check")
for _ in $(seq 1 100); do grep -q "client offers to render panes" "$T"/other/logs/* "$T/other/wheeld.out" 2>/dev/null && break; sleep 0.2; done
for pane in "$OTHER_TERM" "$OTHER_WEB"; do
  if msg=$(o pane shot "$pane" "$SHOTS/no-window-$pane.png" 2>&1) && [ -n "$(png_size "$SHOTS/no-window-$pane.png")" ]; then
    pass "9 $pane of a wheeld no window shows: $(png_size "$SHOTS/no-window-$pane.png") px, $SHOTS/no-window-$pane.png"
  else
    fail "9 $pane of a wheeld no window shows refused: $msg (pairing: $PAIRED)"
  fi
done
got=$(o pane eval "$OTHER_WEB" 'document.querySelector("h1").textContent' 2>&1)
case "$got" in *"NO WINDOW MARKER"*) pass "9 pane eval reads its page";; *) fail "9 pane eval: $got";; esac
got=$(w window ls 2>&1) && pass "9 this machine's wheel window ls answers: $(echo "$got" | head -1)" || fail "9 wheel window ls: $got"

# 10. Feeds of panes no window shows.
feed_url() { "$1" pane feed "$2" | head -1; }
watch_feed() { # wheel-function token-file pane name
  local url; url=$(feed_url "$1" "$3")
  local out="$SHOTS/feed-$4.multipart"
  curl -s -N -m 15 -H "Authorization: Bearer $(cat "$2")" "$url/feed" -o "$out" &
  local reader=$!
  for _ in $(seq 1 120); do grep -a -q "Content-Type: image/jpeg" "$out" 2>/dev/null && break; kill -0 $reader 2>/dev/null || break; sleep 0.1; done
  # The first picture's bytes follow its header: a still pane sends no second one.
  sleep 1
  if grep -a -q "Content-Type: image/jpeg" "$out" 2>/dev/null; then pass "10 $4 ($3) sends pictures"; else fail "10 $4 ($3) sent no picture: $(head -c 300 "$out" 2>/dev/null)"; fi
  kill $reader 2>/dev/null; wait $reader 2>/dev/null
}
watch_feed w "$T/support/token" "$FILL_C" unshown-plugin
watch_feed w "$T/support/token" "$TRAY_B" tray-terminal
watch_feed o "$T/other/support/token" "$OTHER_TERM" no-window-terminal
watch_feed o "$T/other/support/token" "$OTHER_WEB" no-window-browser
# The feed's last whole picture, as a PNG: one with a notice sliding in sends several.
feed_picture() { # multipart png
  python3 -c 'import re, sys
data = open(sys.argv[1], "rb").read()
heads = re.finditer(rb"Content-Length: (\d+)\r\n.*?\r\n\r\n", data, re.S)
picture = [data[h.end():h.end() + int(h[1])] for h in heads if len(data) - h.end() >= int(h[1])][-1]
open(sys.argv[2], "wb").write(picture)' "$1" "$2.jpg"
  sips -s format png "$2.jpg" --out "$2" > /dev/null 2>&1
}
for feed in tray-terminal unshown-plugin; do
  feed_picture "$SHOTS/feed-$feed.multipart" "$SHOTS/feed-$feed.png"
  flat "the $feed feed's picture" "$SHOTS/feed-$feed.png"
done
# Input reaches the page the watcher sees, and `pane eval` reads that same page.
o pane eval "$OTHER_WEB" 'window.heard = ""; addEventListener("keydown", e => window.heard += e.key)' > /dev/null 2>&1
OTHER_AUTH="Authorization: Bearer $(cat "$T/other/support/token")"
URL=$(feed_url o "$OTHER_WEB")
curl -s -m 20 -H "$OTHER_AUTH" "$URL/feed" -o "$SHOTS/feed-input.multipart" &
READER=$!
for _ in $(seq 1 120); do grep -a -q "Content-Type: image/jpeg" "$SHOTS/feed-input.multipart" 2>/dev/null && break; sleep 0.1; done
code=$(curl -s -o "$T/input.txt" -w '%{http_code}' -H "$OTHER_AUTH" -H 'Content-Type: application/json' --data '[{"type":"key","key":"z","x":0,"y":0}]' "$URL/input")
got=$(o pane eval "$OTHER_WEB" 'window.heard' 2>&1)
case "$code $got" in "204 "*z*) pass "10 a key sent to the feed reaches the page";; *) fail "10 feed input: HTTP $code $(cat "$T/input.txt"), page heard $got";; esac
kill $READER 2>/dev/null; wait $READER 2>/dev/null
refused=$(curl -s -m 15 -H "$OTHER_AUTH" "${URL%/*}/app/feed")
case "$refused" in *"no window of the app shows this wheeld"*) pass "10 app feed with no window: $refused";; *) fail "10 app feed: $refused";; esac

# A pane the window shows is fed by the window: the feed stays open and nothing is drawn alone.
watch_shown() { # pane name
  local url out="$SHOTS/feed-$2.multipart"; url=$(feed_url w "$1")
  # Pane ids repeat across the two wheelds, so only lines this feed adds count.
  local before; before=$(grep -c "pane $1: kept-$1 drawn alone" "$T/app.out")
  curl -s -m 20 -H "$AUTH" "$url/feed" -o "$out" &
  local reader=$!
  sleep 6
  if kill -0 $reader 2>/dev/null && grep -a -q "Content-Type: image/jpeg" "$out" 2>/dev/null; then pass "10 $2 ($1) is still fed after 6 s"; else fail "10 $2 ($1) feed ended or sent no picture: $(head -c 300 "$out" 2>/dev/null)"; fi
  kill $reader 2>/dev/null; wait $reader 2>/dev/null
  [ "$(grep -c "pane $1: kept-$1 drawn alone" "$T/app.out")" -gt "$before" ] && fail "10 $2 ($1) was drawn alone" || pass "10 $2 ($1) was not drawn alone"
}
SHOWN_WEB=$(w pane split "$TERM_A" right)
w pane kind "$SHOWN_WEB" browser --page "http://127.0.0.1:$PAGE_PORT/other.html" > /dev/null
for _ in $(seq 1 100); do w pane info "$SHOWN_WEB" 2>/dev/null | grep -q "Mac" && break; sleep 0.2; done
watch_shown "$TERM_A" shown-terminal
watch_shown "$SHOWN_WEB" shown-browser

echo "app log lines about shots:"; grep -E "pane p[0-9]+: (shot|drawn alone)" "$T/app.out" | tail -n 16
[ "$FAILS" -eq 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
