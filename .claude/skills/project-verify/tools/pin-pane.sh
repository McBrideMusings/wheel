#!/bin/bash
# A pinned pane's page (`wheel pane pin`), in the hidden Mac app: it loads in a space never shown
# and one playing sound keeps playing once backgrounded, while an unpinned one does neither; unpinning a backgrounded
# pane closes it. Each page reports its video's position to a server here on every `timeupdate`.
# Needs ffmpeg and a built Wheel Dev app.
#   .claude/skills/project-verify/tools/pin-pane.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
# WHEELD and WHEEL name the daemon and the command; by default they are the app's own.
set -u
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEEL=${WHEEL:-$APP/Contents/Helpers/wheel}
WHEELD=${WHEELD:-$(ls -d "$APP"/Contents/Helpers/*.wheelserver/Contents/MacOS/wheeld)}
T=${PIN_DIR:-/private/tmp/claude/wheel/pin-pane-check}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
WEB=$(free_port)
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
mkdir -p "$T/support" "$T/logs" "$T/home" "$T/a" "$T/b" "$T/www"
ffmpeg -loglevel error -y -f lavfi -i testsrc=size=320x240:rate=15 -f lavfi -i "sine=frequency=300:sample_rate=48000" -t 120 \
  -af volume=0.004 -c:v libx264 -pix_fmt yuv420p -c:a aac -movflags +faststart "$T/www/clip.mp4" || exit 1
cat > "$T/serve.py" <<'PY'
import http.server, os, re, sys, time
www, port, beats = sys.argv[1], int(sys.argv[2]), open(sys.argv[3], "a", buffering=1)
PAGE = b"""<!doctype html><title>media page</title><video src=/clip.mp4></video><script>
var name = location.pathname.slice(1), v = document.querySelector("video");
v.ontimeupdate = function () { fetch("/beat?" + name + "&" + v.currentTime); };
setInterval(function () { fetch("/beat?alive-" + name + "&0"); }, 500);
</script>"""
class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/beat":
            name, at = query.split("&")
            beats.write(f"{time.time()} {name} {at}\n")
        media = path == "/clip.mp4"
        body = open(os.path.join(www, "clip.mp4"), "rb").read() if media else b"" if path == "/beat" else PAGE
        asked = re.match(r"bytes=(\d+)-(\d*)", self.headers.get("Range", "")) if media else None
        start, end = (int(asked[1]), min(int(asked[2] or len(body) - 1), len(body) - 1)) if asked else (0, len(body) - 1)
        self.send_response(206 if asked else 200)
        self.send_header("Content-Type", "video/mp4" if media else "text/html")
        self.send_header("Content-Length", str(end - start + 1))
        if media: self.send_header("Accept-Ranges", "bytes")
        if asked: self.send_header("Content-Range", f"bytes {start}-{end}/{len(body)}")
        self.end_headers()
        try: self.wfile.write(body[start:end + 1])
        except OSError: pass
http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY
python3 "$T/serve.py" "$T/www" "$WEB" "$T/beats" &
PIDS+=($!)
touch "$T/beats"

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --usage-fixture "$HERE/no-usage.json" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
debug() { curl -s -m 5 -X "$1" -H "Authorization: Bearer $(cat "$T/support/token")" "http://127.0.0.1:$DEBUG$2"; }
first_pane() { w pane ls | awk -v s="$1" '$1 == s {print $2; exit}'; }
page() { w pane kind "$1" browser --page "http://127.0.0.1:$WEB/$2" > /dev/null; }

SPACE_A=$(w space new --dir "$T/a")
TERM_A=$(first_pane "$SPACE_A")
w pane kind "$TERM_A" terminal > /dev/null
SPACE_B=$(w space new --dir "$T/b")
TERM_B=$(first_pane "$SPACE_B")
w pane kind "$TERM_B" terminal > /dev/null
BG_PINNED=$(w pane split "$TERM_A" right)
BG_PLAIN=$(w pane split "$TERM_A" down)
UNSEEN_PINNED=$(w pane split "$TERM_B" right)
UNSEEN_PLAIN=$(w pane split "$TERM_B" down)
page "$BG_PINNED" bgpinned
page "$BG_PLAIN" bgplain
page "$UNSEEN_PINNED" unseenpinned
page "$UNSEEN_PLAIN" unseenplain
w pane pin "$UNSEEN_PINNED" on && w pane pin "$BG_PINNED" on && pass "wheel pane pin is accepted" || fail "wheel pane pin is refused"
# A plugin's HTML page is the same web view under another pane kind. It reports each time it loads.
plugin() {
  mkdir -p "$1/.wheel/plugins/pinpage/web" && touch "$1/wheel.toml"
  printf '[plugin]\nid = "pinpage"\nversion = "1.0.0"\n' > "$1/.wheel/plugins/pinpage/wheel-plugin.toml"
  for n in kept closed unseen; do
    printf '[[pane]]\nid = "%s"\ntitle = "%s"\npage = "web/%s.html"\n' "$n" "$n" "$n" >> "$1/.wheel/plugins/pinpage/wheel-plugin.toml"
    printf '<!doctype html><title>%s</title><p>%s</p><script src="%s.js"></script>\n' "$n" "$n" "$n" > "$1/.wheel/plugins/pinpage/web/$n.html"
    printf 'new Image().src = "http://127.0.0.1:%s/beat?load-%s&" + Date.now()\n' "$WEB" "$n" > "$1/.wheel/plugins/pinpage/web/$n.js"
  done
}
plugin "$T/a"
plugin "$T/b"
plug() { w pane kind "$1" plugin --plugin pinpage --plugin-pane "$2" > /dev/null; }
PLUG_KEPT=$(w pane split "$BG_PINNED" down)
PLUG_CLOSED=$(w pane split "$BG_PLAIN" right)
PLUG_UNSEEN=$(w pane split "$UNSEEN_PINNED" down)
plug "$PLUG_KEPT" kept
plug "$PLUG_CLOSED" closed
plug "$PLUG_UNSEEN" unseen
w pane pin "$PLUG_KEPT" on && w pane pin "$PLUG_UNSEEN" on || fail "a plugin page pane refuses the pin"
w status --json | grep -q '"pinned": *true' && pass "status says the pane is pinned" || fail "status does not say a pane is pinned"

launch() {
  env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
    WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE_A" \
    "$APP/Contents/MacOS/Wheel" --space "$SPACE_A" > "$T/app.out" 2>&1 &
  APP_PID=$!
  PIDS+=($APP_PID)
}
launch

beats() { grep -c " $1 " "$T/beats"; }
reports() { for _ in $(seq 1 100); do [ "$(beats "$1")" -ge 4 ] && return 0; sleep 0.2; done; return 1; }
goes_on() { local n; n=$(beats "$1"); sleep 4; [ "$(beats "$1")" -gt "$n" ]; }

# Started by hand, as the person starts it, while the pane is on screen.
play() { w pane eval "$1" 'document.querySelector("video").play(); 1' > /dev/null; }

reports alive-bgpinned && reports alive-bgplain && pass "the shown space's pages load" || fail "the shown space's pages never loaded"
reports alive-unseenpinned && pass "a pinned page in a space never shown loads" || fail "a pinned page in a space never shown did not load"
[ "$(beats alive-unseenplain)" = 0 ] && pass "an unpinned page in a space never shown is not loaded" || fail "an unpinned page in a space never shown loaded"

debug POST "/window/snapshot?path=$T/header.png" > /dev/null && echo "shot: $T/header.png"

play "$BG_PINNED"
play "$BG_PLAIN"
reports bgpinned && reports bgplain && pass "both shown pages play" || fail "a shown page does not play"

w pane background "$BG_PINNED" > /dev/null
w pane background "$BG_PLAIN" > /dev/null
sleep 30  # past the 8 s after which a silent hidden page stops running
goes_on bgpinned && pass "a pinned page's sound plays on backgrounded" || fail "a pinned page stopped playing when backgrounded"
goes_on alive-bgplain && fail "an unpinned page runs on backgrounded" || pass "an unpinned page closes when backgrounded"

at_least() { for _ in $(seq 1 100); do [ "$(beats "$1")" -ge "$2" ] && return 0; sleep 0.2; done; return 1; }
at_least load-unseen 1 && pass "a pinned plugin page in a space never shown loads" || fail "a pinned plugin page in a space never shown did not load"
at_least load-kept 1 && at_least load-closed 1 || fail "the shown plugin pages never loaded"
w pane background "$PLUG_KEPT" > /dev/null
w pane background "$PLUG_CLOSED" > /dev/null
sleep 3
w pane background "$PLUG_KEPT" > /dev/null
w pane background "$PLUG_CLOSED" > /dev/null
at_least load-closed 2 && pass "an unpinned plugin page closes when backgrounded and loads again" || fail "an unpinned plugin page did not load again"
[ "$(beats load-kept)" = 1 ] && pass "a pinned plugin page stays loaded through backgrounding" || fail "a pinned plugin page loaded $(beats load-kept) times"

# Started again, the app loads a pinned page that is already backgrounded.
kill "$APP_PID"; wait "$APP_PID" 2>/dev/null; sleep 1
: > "$T/beats"
launch
# A silent hidden page stops running after a few seconds, so one report shows it loaded.
loaded() { for _ in $(seq 1 100); do [ "$(beats "$1")" -ge 1 ] && return 0; sleep 0.2; done; return 1; }
loaded alive-bgpinned && pass "a backgrounded pinned page loads when the app starts" || fail "a backgrounded pinned page did not load at start"

# Unpinned, the page closes: pinning it again loads it afresh.
loads() { grep -c "pane $BG_PINNED: pinned, loaded unseen" "$T/home/Library/Logs/wheel-dev/mac-app/spool.jsonl"; }
N=$(loads)
w pane pin "$BG_PINNED" off > /dev/null
sleep 2
w pane pin "$BG_PINNED" on > /dev/null
for _ in $(seq 1 50); do [ "$(loads)" -gt "$N" ] && break; sleep 0.2; done
[ "$(loads)" -gt "$N" ] && pass "unpinning a backgrounded page closes it, and pinning loads it again" || fail "unpinning did not close the backgrounded page"

echo
[ "$FAILS" = 0 ] && echo "pin-pane: all passed" || echo "pin-pane: $FAILS failed"
exit "$FAILS"
