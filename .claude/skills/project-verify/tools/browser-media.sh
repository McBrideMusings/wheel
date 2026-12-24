#!/bin/bash
# Media in browser panes, in the hidden Mac app: an MP4 opened as the page itself loads with no failure,
# and a page that leaves for good (pane closed, closed while recorded, pane turned into a terminal, space closed, popup closed)
# stops playing at once, while one that is only out of sight plays on. Each page reports its video's
# position to a server here on every `timeupdate`; the reports after a close are what still played.
# The clip's sound is 66 dB below full scale. Needs ffmpeg and a built Wheel Dev app.
#   .claude/skills/project-verify/tools/browser-media.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
# WHEELD and WHEEL name the daemon and the command; by default they are the app's own.
set -u
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEEL=${WHEEL:-$APP/Contents/Helpers/wheel}
WHEELD=${WHEELD:-$(ls -d "$APP"/Contents/Helpers/*.wheelserver/Contents/MacOS/wheeld)}
T=${BM_DIR:-/private/tmp/claude/wheel/browser-media-check}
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
PAGE = b"""<!doctype html><title>media page</title><video src=/clip.mp4 autoplay></video><script>
var name = location.pathname.slice(1), v = document.querySelector("video");
v.ontimeupdate = function () { fetch("/beat?" + name + "&" + v.currentTime); };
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
FILE=$(w pane split "$TERM_A" right)
CLOSED=$(w pane split "$TERM_A" down)
TURNED=$(w pane split "$FILE" down)
OPENER=$(w pane split "$CLOSED" right)
RECORDED=$(w pane split "$TURNED" right)
page "$FILE" clip.mp4
page "$CLOSED" closed
page "$TURNED" turned
page "$OPENER" opener
page "$RECORDED" recorded

env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE_A" \
  "$APP/Contents/MacOS/Wheel" --space "$SPACE_A" > "$T/app.out" 2>&1 &
PIDS+=($!)

beats() { grep -c " $1 " "$T/beats"; }
plays() { # name: whether its video starts within 15 s
  for _ in $(seq 1 75); do [ "$(beats "$1")" -ge 4 ] && return 0; sleep 0.2; done
  return 1
}
started() { plays "$1" && pass "$2 plays" || fail "$2 never played"; }
silent() { # name, what: it played in the second before $GONE and its last report came within 0.5 s after
  python3 - "$T/beats" "$1" "$GONE" <<'PY' && pass "$2 stops playing" || fail "$2 plays on, or was not playing"
import sys
after = [float(l.split()[0]) - float(sys.argv[3]) for l in open(sys.argv[1]) if l.split()[1] == sys.argv[2]]
last = max(after)
print(f"     last report {last:+.2f} s from the close")
sys.exit(not -1 < last < 0.5)
PY
}
now() { python3 -c 'import time; print(time.time())'; }

started closed "a page with a video"
started turned "a second page"
started opener "a third page"
started recorded "a fourth page"

# 1. The MP4 as the page itself.
for _ in $(seq 1 50); do w pane where "$FILE" 2>&1 | grep -q clip.mp4 && break; sleep 0.2; done
STATE=$(debug GET /state)
echo "$STATE" > "$T/state.json"
echo "     where: $(w pane where "$FILE" 2>&1)"
grep -h "browser pane $FILE " -r "$T/app.out" "$T/state.json" "$T/home/Library/Logs" 2>/dev/null | grep -o "browser pane $FILE [a-z][^\"\\]*" | sort -u | sed 's/^/     log: /'
python3 - "$T/state.json" "$FILE" <<'PY' && pass "an MP4 opened as the page shows no failure" || fail "an MP4 opened as the page shows a failure"
import json, sys
pane = json.load(open(sys.argv[1]))["panes"][sys.argv[2]]
print("     state:", json.dumps({k: v for k, v in pane.items() if k in ("browser", "failure", "page", "loads", "failures", "title", "url")})[:600])
sys.exit("Plug-in handled load" in json.dumps(pane))
PY
AT=$(w pane eval "$FILE" 'document.querySelector("video").currentTime' 2>&1)
sleep 1
LATER=$(w pane eval "$FILE" 'document.querySelector("video").currentTime' 2>&1)
python3 -c 'import sys; sys.exit(not float(sys.argv[2]) > float(sys.argv[1]))' "$AT" "$LATER" && pass "the MP4 plays ($AT s, then $LATER s)" || fail "the MP4 does not play ($AT, then $LATER)"
w pane shot "$FILE" "$T/file.png" > /dev/null 2>&1
w pane eval "$FILE" 'document.querySelector("video").ontimeupdate = function () { fetch("/beat?file&" + this.currentTime); }; 1' > /dev/null
started file "the MP4's own page"

# 2. Pages that leave for good.
w pane eval "$OPENER" 'window.child = window.open("/popup", "", "width=300,height=300"); window.other = window.open("/popup2", "", "width=300,height=300"); 1' > /dev/null
started popup "a popup"
GONE=$(now); w pane eval "$OPENER" 'child.close(); 1' > /dev/null; sleep 4
silent popup "a closed popup"

for p in "$FILE:file:the MP4 in a closed pane" "$CLOSED:closed:a page in a closed pane"; do
  IFS=: read -r pane name what <<< "$p"
  GONE=$(now); w pane close "$pane" > /dev/null; sleep 4
  silent "$name" "$what"
done
w pane record "$RECORDED" "$T/recorded.mp4" --seconds 11 --composite > "$T/record.out" 2>&1 & RECORD=$!
sleep 6  # a recording's first 4 s pause the video while its view changes window
GONE=$(now); w pane close "$RECORDED" > /dev/null; sleep 4
silent recorded "a page closed while it is recorded"
GONE=$(now); w pane kind "$TURNED" terminal > /dev/null; sleep 4
silent turned "a page whose pane turned into a terminal"

# 3. A page only out of sight.
SPACE_B=$(w space new --dir "$T/b")
debug POST "/focus?space=$SPACE_B" > /dev/null
sleep 2
N=$(beats opener); sleep 2
[ "$(beats opener)" -gt "$N" ] && pass "a page in a space out of sight plays on" || fail "a page in a space out of sight stopped"

GONE=$(now); w space close "$SPACE_A" > "$T/space-close.out" 2>&1; sleep 4
silent opener "a page in a closed space"
kill -0 "$RECORD" 2>/dev/null && fail "the recording of a closed page never answers" || pass "the recording of a closed page answers: $(cat "$T/record.out")"

echo
[ "$FAILS" = 0 ] && echo "browser-media: all passed" || echo "browser-media: $FAILS failed"
exit "$FAILS"
