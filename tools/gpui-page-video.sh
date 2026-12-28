#!/bin/bash
# Check wheel-7re2: an artifact page's <video> plays and seeks in a web pane, and afterwards that
# pane and another artifact pane still load files they never asked for before.
# A throwaway wheeld and the hidden GPUI app (never shown, never focused); every probe is a script
# run in the web pane's WKWebView through the app's /web/eval.
# Case 1: a range request to wheeld for the video gets 206 with Content-Range.
# Case 2: the video reaches readyState 4 and plays (currentTime advances, muted autoplay).
# Case 3: seeking to the middle lands there and the video plays on from it.
# Case 4: after the video, the same page fetches a new file.
# Case 5: after the video, a second artifact pane loads its page and a new image.
#
#   tools/gpui-page-video.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/page-video}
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
: > "$T/machine.toml"
# 20 s of H.264 and AAC, large enough that WebKit's media loader asks for byte ranges.
ffmpeg -loglevel error -f lavfi -i testsrc=duration=20:size=1280x720:rate=30 -f lavfi -i sine=frequency=440:duration=20 \
  -c:v libx264 -pix_fmt yuv420p -b:v 3M -c:a aac -movflags +faststart -shortest "$T/clip.mp4" || { echo "ffmpeg failed"; exit 1; }
echo "clip.mp4: $(stat -f %z "$T/clip.mp4") bytes"

env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
VIDEO=$(w artifact new video --space "$SPACE")
cp "$T/clip.mp4" "$VIDEO/clip.mp4"
cat > "$VIDEO/index.html" <<'HTML'
<!doctype html><title>video</title>
<video id="v" src="clip.mp4" muted playsinline autoplay preload="auto" width="320"></video>
HTML
# PAGE_DIR=<folder>: show a copy of a real page instead, whose <video> has id "v".
[ -n "${PAGE_DIR:-}" ] && cp -R "$PAGE_DIR"/. "$VIDEO"/
OTHER=$(w artifact new other --space "$SPACE")
echo "<p id=p>other page</p>" > "$OTHER/index.html"
w pane kind "$PANE" web --artifact video > /dev/null
echo "space $SPACE: video pane $PANE ($VIDEO)"

# Case 1: wheeld answers a byte range with 206.
curl -s -m 10 -o /dev/null -D "$T/range.txt" -H "$AUTH" -H 'Range: bytes=0-99' "http://127.0.0.1:$PORT/artifacts/$PANE/clip.mp4"
if grep -q '^HTTP/1.1 206' "$T/range.txt" && grep -qi '^content-range: bytes 0-99/' "$T/range.txt"; then pass "1 range request: $(head -1 "$T/range.txt" | tr -d '\r'), $(grep -i '^content-range' "$T/range.txt" | tr -d '\r')"
else fail "1 range request: $(tr -d '\r' < "$T/range.txt" | tr '\n' ' ')"; fi

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# eval <pane> <js>: the script's result in the pane's page, as the debug server's JSON.
evaljs() {
  python3 -c 'import json,sys; print(json.dumps({"pane": sys.argv[1], "js": sys.argv[2]}))' "$1" "$2" > "$T/eval.json"
  curl -s -m 10 -H "$AUTH" -X POST --data-binary @"$T/eval.json" "http://127.0.0.1:$DEBUG/web/eval" 2>/dev/null
}
# wait_eval <pane> <js> <want> [tries]: retry every 0.2 s until the result holds <want>.
wait_eval() {
  for _ in $(seq 1 "${4:-75}"); do
    out=$(evaljs "$1" "$2")
    case "$out" in *"$3"*) echo "$out"; return 0 ;; esac
    sleep 0.2
  done
  echo "$out"
  return 1
}
state='(function(){var v=document.getElementById("v"); if(!v) return "no video"; return "rs="+v.readyState+" t="+v.currentTime.toFixed(2)+" d="+v.duration+" paused="+v.paused+" err="+(v.error&&v.error.code)})()'

wait_eval "$PANE" 'document.readyState' "complete" > "$T/ready.txt" || fail "video page never loaded: $(cat "$T/ready.txt")"

# Case 2
if wait_eval "$PANE" "$state" "rs=4" 100 > "$T/case2a.txt"; then
  evaljs "$PANE" 'document.getElementById("v").play(); "play"' > /dev/null
  T0=$(evaljs "$PANE" 'document.getElementById("v").currentTime')
  sleep 1.5
  S2=$(evaljs "$PANE" "$state")
  T1=$(evaljs "$PANE" 'document.getElementById("v").currentTime')
  if python3 -c 'import json,sys; a=json.loads(sys.argv[1]); b=json.loads(sys.argv[2]); g=lambda o: float(o.get("result", o) if isinstance(o, dict) else o); sys.exit(0 if g(b) - g(a) > 0.5 else 1)' "$T0" "$T1" 2>/dev/null
  then pass "2 the video plays: $S2"; else fail "2 the video is ready but does not advance: $T0 -> $T1, $S2"; fi
else fail "2 the video never became ready: $(cat "$T/case2a.txt")"; fi

# Case 3
evaljs "$PANE" 'var v=document.getElementById("v"); v.currentTime=12; "seek"' > /dev/null
if wait_eval "$PANE" '(function(){var v=document.getElementById("v"); return (v.currentTime>=12 && !v.seeking && v.readyState>=3) ? "seeked "+v.currentTime.toFixed(2) : "at "+v.currentTime.toFixed(2)+" seeking="+v.seeking+" rs="+v.readyState})()' "seeked" 50 > "$T/case3.txt"
then pass "3 seek: $(cat "$T/case3.txt")"; else fail "3 seek: $(cat "$T/case3.txt")"; fi

# Case 4
echo "fresh $(date +%s)" > "$VIDEO/fresh.txt"
evaljs "$PANE" 'window.fresh="waiting"; fetch("fresh.txt").then(r=>r.text()).then(t=>window.fresh="got "+t.trim(), e=>window.fresh="error "+e); "sent"' > /dev/null
if wait_eval "$PANE" 'window.fresh' "got fresh" 50 > "$T/case4.txt"; then pass "4 the page fetched a new file: $(cat "$T/case4.txt")"
else fail "4 the page's new file never arrived: $(cat "$T/case4.txt")"; fi

# Case 5
cp "$ROOT/clients/gpui/server/ServerIcon.svg" "$OTHER/new.svg" 2>/dev/null || echo '<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>' > "$OTHER/new.svg"
OTHER_PANE=$(w pane split "$PANE" down)
w pane kind "$OTHER_PANE" web --artifact other > /dev/null
if wait_eval "$OTHER_PANE" '(document.getElementById("p")||{}).textContent' "other page" 75 > "$T/case5a.txt"; then
  evaljs "$OTHER_PANE" 'window.img="waiting"; var i=new Image(); i.onload=()=>window.img="loaded "+i.naturalWidth; i.onerror=()=>window.img="error"; i.src="new.svg"; "sent"' > /dev/null
  if wait_eval "$OTHER_PANE" 'window.img' "loaded" 50 > "$T/case5b.txt"; then pass "5 a second artifact pane loaded its page and a new image: $(cat "$T/case5b.txt")"
  else fail "5 the second pane's new image never loaded: $(cat "$T/case5b.txt")"; fi
else fail "5 the second artifact pane never drew: $(cat "$T/case5a.txt")"; fi

[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
