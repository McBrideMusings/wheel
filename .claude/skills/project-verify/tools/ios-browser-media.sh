#!/usr/bin/env bash
# § iOS browser pane, media: a video file opened as a phone browser pane's page plays in the pane and shows no
# failure, from the Mac's loopback (through wheeld's /loopback, loaded before its pane comes on screen) and from a
# network address, and an address nothing answers still shows its failure. The page loaded off screen starts under the
# pane's header, not behind it, and stays so when the header tucks away and comes back; a page scrolled 10 pt keeps its place then. The clip has no sound.
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), ffmpeg and a pool
# simulator. WHEEL_IOS_HOST (default: the Mac's first non-loopback IPv4 address) serves the network
# address. WHEEL_SHOTS, when set, receives ios-browser-media-{loopback,network,refused}.png.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
HOST="${WHEEL_IOS_HOST:-$(ifconfig | awk '/inet / && $2 != "127.0.0.1" { print $2; exit }')}"
UDID=""
SITE_PID=""
ios_cleanup() { [ -n "$SITE_PID" ] && kill "$SITE_PID" 2>/dev/null; [ -n "$UDID" ] && { xcrun simctl terminate "$UDID" "$BUNDLE"; "$SIM" release; } >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
[ -n "$HOST" ] || { echo "no non-loopback address; set WHEEL_IOS_HOST" >&2; exit 2; }

next_port() { PORT=$(($1 + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT"; }
PORT="$(pick_port)"; RPORT="$(next_port "$PORT")"; SPORT="$(next_port "$RPORT")"; DEAD="$(next_port "$SPORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

# WebKit plays a video only from a server that answers Range, which python's http.server does not.
ffmpeg -loglevel error -y -f lavfi -i testsrc=size=320x240:rate=15 -t 60 -c:v libx264 -pix_fmt yuv420p -movflags +faststart "$SCR/clip.mp4" || exit 2
cat >"$SCR/serve.py" <<'PY'
import http.server, re, sys, threading
clip = open(sys.argv[1], "rb").read()
class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path == "/tall.html":
            page = b"<!doctype html><meta name=viewport content='width=device-width'>" + b"<p>line</p>" * 80
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)
            return
        asked = re.match(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        start, end = (int(asked[1]), min(int(asked[2] or len(clip) - 1), len(clip) - 1)) if asked else (0, len(clip) - 1)
        self.send_response(206 if asked else 200)
        self.send_header("Content-Type", "video/mp4")
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Accept-Ranges", "bytes")
        if asked: self.send_header("Content-Range", f"bytes {start}-{end}/{len(clip)}")
        self.end_headers()
        try: self.wfile.write(clip[start:end + 1])
        except OSError: pass
servers = [http.server.ThreadingHTTPServer((host, int(sys.argv[2])), Handler) for host in sys.argv[3:]]
for s in servers[1:]: threading.Thread(target=s.serve_forever, daemon=True).start()
servers[0].serve_forever()
PY
python3 "$SCR/serve.py" "$SCR/clip.mp4" "$SPORT" 127.0.0.1 "$HOST" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
check "the clip serves on 127.0.0.1:$SPORT" poll 20 curl -sf -o /dev/null "http://127.0.0.1:$SPORT/clip.mp4"

mkdir -p "$SCR/proj" "$SCR/other"
w space new --dir "$SCR/proj" >/dev/null
PANE="$(w space ls --json | jget 0.panes.0)"
w pane kind "$PANE" browser --page "http://localhost:$SPORT/clip.mp4" >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
PLOG="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"
rm -f "$PLOG"
SEEN=0
since() { tail -n "+$((SEEN + 1))" "$PLOG" 2>/dev/null | grep "browser pane $PANE "; }
said() { since | grep -q -- "$1"; }
ended() { said "loaded" || said "failed to load"; }
position() { w pane eval "$PANE" 'document.querySelector("video").currentTime' --on phone 2>&1; }
moves() { local a b; a="$(position)"; sleep 1; b="$(position)"; echo "$a s, then $b s"; awk -v a="$a" -v b="$b" 'BEGIN { exit !(b + 0 > a + 0) }'; }
shot() { [ -z "${WHEEL_SHOTS:-}" ] || { mkdir -p "$WHEEL_SHOTS"; sleep 1; xcrun simctl io "$UDID" screenshot "$WHEEL_SHOTS/ios-browser-media-$1.png" >/dev/null 2>&1; }; }
inline() { [ "$(w pane eval "$PANE" 'document.querySelector("video").webkitDisplayingFullscreen' --on phone 2>&1)" = false ]; }
loads_clean() {
  check "$1: the load ends" poll 30 ended
  sleep 1
  since | sed 's/^/     /'
  check "$1: the page counts as loaded" said "loaded"
  check "$1: no failure" sh -c "! tail -n +$((SEEN + 1)) '$PLOG' | grep -q 'browser pane $PANE failed to load'"
}
plays_in_pane() {
  check "$1: the video plays" poll 10 moves
  check "$1: it plays in the pane, not in the full-screen player" inline
  shot "$1"
}

# The phone opens on another space, so the video loads in a pane that is not on screen, then switches to it.
w space new --dir "$SCR/other" >/dev/null
SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off SIMCTL_CHILD_WHEEL_START_SPACE=other \
  xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
loads_clean loopback
w pane focus "$PANE" >/dev/null
plays_in_pane loopback
at_top() { [ "$(w pane eval "$PANE" scrollY --on phone 2>&1)" = 0 ]; }
press() { printf '%s %s' "$PANE" "$1" >"$(dirname "$PLOG")/toolbar-press"; }
check "loopback: a page loaded off screen starts clear of the header" at_top
tuck_and_show() {
  SEEN="$(wc -l <"$PLOG")"
  press collapse
  check "$1: the header tucks away" poll 10 said "bars collapsed"
  press show
  check "$1: the header comes back" poll 10 said "bars shown by tap"
  sleep 1
}
tuck_and_show loopback
check "loopback: the page is still clear of the header" at_top

SEEN="$(wc -l <"$PLOG")"
w pane page "$PANE" "http://$HOST:$SPORT/clip.mp4" --on phone >/dev/null
loads_clean network
plays_in_pane network

# A page scrolled by less than the header's change in height keeps its place.
SEEN="$(wc -l <"$PLOG")"
w pane page "$PANE" "http://$HOST:$SPORT/tall.html" --on phone >/dev/null
check "a tall page loads" poll 30 said "loaded"
w pane eval "$PANE" 'scrollTo(0, 10); 1' --on phone >/dev/null
sleep 1
tuck_and_show "scrolled page"
eq "a page scrolled 10 pt stays there" "$(w pane eval "$PANE" scrollY --on phone 2>&1)" 10

SEEN="$(wc -l <"$PLOG")"
w pane page "$PANE" "http://$HOST:$DEAD/" --on phone >/dev/null
check "an address nothing answers still fails" poll 30 said "failed to load"
since | sed 's/^/     /'
shot refused
finish
