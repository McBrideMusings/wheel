#!/usr/bin/env bash
# The phone's copy of a watched browser pane (ADR-0083, wheel-hbjeb): `/feed/<pane>/phone` sends
# pictures of the phone's own page with the finger's place in them, the pane is marked and Stop
# Watching ends the feed, and `pane eval --on phone --frame` reads inside a frame from another
# origin. Driven by WheelPhoneUITests/PaneFeedUITests.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator. Run
# with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

# The simulator sends a framed game no touches unless the outer page listens for them too, with or
# without this feature.
# A page holding a game from another origin (127.0.0.1 inside localhost): a WebGL ground that
# keeps drawing, and a red dot where the finger went down.
SITE="$SCR/site"
mkdir -p "$SITE"
cat >"$SITE/index.html" <<EOF
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1"><title>portal</title>
<style>html,body{margin:0;height:100%;-webkit-user-select:none;-webkit-touch-callout:none}iframe{border:0;width:100%;height:100%}</style>
<script>addEventListener('touchstart', function () {})</script>
<iframe src="http://127.0.0.1:$SPORT/game.html"></iframe>
EOF
cat >"$SITE/game.html" <<'EOF'
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1">
<style>html,body{margin:0;height:100%;touch-action:none;overflow:hidden;-webkit-user-select:none;-webkit-touch-callout:none}canvas{width:100%;height:100%}
#dot{position:fixed;width:12px;height:12px;border-radius:6px;background:#f00;display:none}</style>
<canvas id=c></canvas><div id=dot></div>
<script>
var g = c.getContext('webgl'); window.frames_ = 0; window.hit = null;
(function draw() { frames_++; g.clearColor(0, 0.2 + (frames_ % 60) / 200, 0.6, 1); g.clear(g.COLOR_BUFFER_BIT); requestAnimationFrame(draw) })();
window.seen = [];
['touchstart', 'pointerdown', 'pointercancel', 'pointerup', 'touchend'].forEach(function (n) { addEventListener(n, function () { seen.push(n) }, true) });
addEventListener('pointerdown', function (e) { hit = [e.clientX, e.clientY]; dot.style.display = 'block'; dot.style.left = (e.clientX - 6) + 'px'; dot.style.top = (e.clientY - 6) + 'px' });
</script>
EOF
echo '<!doctype html>moved' >"$SITE/other.html"
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SITE" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
WATCH_PID=""
trap '[ -n "$WATCH_PID" ] && kill "$WATCH_PID" 2>/dev/null; kill "$SITE_PID" 2>/dev/null; ios_cleanup' EXIT
check "the page serves on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane kind "$P1" browser --page "http://localhost:$SPORT/index.html" >/dev/null
w pane focus "$P1" >/dev/null

peval() { w pane eval "$P1" "$1" --on phone "${@:2}" 2>&1; }
game() { peval "$1" --frame "http://127.0.0.1:$SPORT/"; }
TOKEN="$(cat "$INST/token")"
watch_code() { curl -s -o /dev/null -w '%{http_code}' --max-time 15 -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:$PORT/feed/$1"; }

ios_ui_start PaneFeedUITests/testAWatchedPaneIsMarkedAndStopped

if step loaded; then
  check "the phone loads the browser page" poll 30 plog "browser pane $P1 loaded"
  check "the game in the frame runs" poll 30 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane eval '$P1' 'frames_ > 5' --on phone --frame 'http://127.0.0.1:$SPORT/' 2>/dev/null | grep -q true"
  eq "without --frame the page cannot see the game's state" "$(peval 'typeof window.frames_')" '"undefined"'
  eq "an expression with no value in the frame prints null" "$(game 'window.nothing')" "null"
  check "a frame nobody has is refused with the frames listed" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane eval '$P1' 1 --on phone --frame 'https://nowhere.test/' 2>&1 | grep -q 'game.html'"
  eq "the Mac's copy has no sender here" "$(watch_code "$P1/feed")" 409
  ADDRESS="$(w pane feed "$P1" --on phone | head -1)"
  eq "the phone's address" "${ADDRESS##*/feed/}" "$P1/phone"
  curl -sN --max-time 120 -D "$SCR/feed.headers" -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:$PORT/feed/$P1/phone/feed" >"$SCR/feed.bin" &
  WATCH_PID=$!
  check "pictures arrive" poll 30 grep -qa 'X-Time-Ms' "$SCR/feed.bin"
  ack loaded
fi
if step pressed; then
  # The last picture labelled with a finger, and where the page drew its dot.
  python3 - "$SCR/feed.bin" "$SHOTS/feed-picture.jpg" >"$SCR/pointer" <<'EOF'
import re, sys
data = open(sys.argv[1], 'rb').read()
found = None
for part in data.split(b'--wheel-feed\r\n'):
    head, _, body = part.partition(b'\r\n\r\n')
    at = re.search(rb'X-Pointer: (\d+),(\d+)', head)
    length = re.search(rb'Content-Length: (\d+)', head)
    if at and length and len(body) >= int(length[1]):
        found = (at, body[:int(length[1])], b'X-Buttons: left' in head)
if found:
    open(sys.argv[2], 'wb').write(found[1])
    print(found[0][1].decode(), found[0][2].decode(), 'left' if found[2] else 'none')
EOF
  read -r FX FY BUTTON <"$SCR/pointer"
  eq "a held finger is sent as the left button" "$BUTTON" left
  # The red dot's middle in that picture, in its pixels.
  sips -s format bmp "$SHOTS/feed-picture.jpg" --out "$SCR/picture.bmp" >/dev/null
  DOT="$(python3 - "$SCR/picture.bmp" <<'EOF'
import struct, sys
b = open(sys.argv[1], 'rb').read()
start, = struct.unpack_from('<I', b, 10)
w, h = struct.unpack_from('<ii', b, 18)
bpp, = struct.unpack_from('<H', b, 28)
step = bpp // 8
row = (w * step + 3) // 4 * 4
xs, ys = [], []
for y in range(abs(h)):
    line = start + (abs(h) - 1 - y if h > 0 else y) * row
    for x in range(w):
        blue, green, red = b[line + x * step:line + x * step + 3]
        if red > 200 and green < 70 and blue < 70:
            xs.append(x); ys.append(y)
print(f'{sum(xs) // len(xs)} {sum(ys) // len(ys)}' if xs else 'none none')
EOF
)"
  read -r DX DY <<<"$DOT"
  check "the pointer ($FX,$FY) is where the page drew the finger ($DX,$DY), within 8 px" sh -c "[ '$DX' != none ] && [ \$(( $FX - $DX )) -le 8 ] && [ \$(( $DX - $FX )) -le 8 ] && [ \$(( $FY - $DY )) -le 8 ] && [ \$(( $DY - $FY )) -le 8 ]"
  eq "the phone's copy takes no input" "$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -d '[{"type":"click","x":1,"y":1}]' "http://127.0.0.1:$PORT/feed/$P1/phone/input")" 403
  echo "the page recorded the finger at $(game 'JSON.stringify(hit)')"
  HEARD="$(game 'seen.join()')"
  echo "the page heard $HEARD"
  check "the page heard the finger" sh -c "echo '$HEARD' | grep -q pointerdown"
  SIZE="$(wc -c <"$SCR/feed.bin")"; sleep 2
  check "pictures keep coming while the page is in front" [ "$(wc -c <"$SCR/feed.bin")" -gt "$SIZE" ]
  ack pressed
fi
if step covered; then
  SIZE="$(wc -c <"$SCR/feed.bin")"; sleep 3
  eq "no picture is sent while the panes list covers the page" "$(wc -c <"$SCR/feed.bin")" "$SIZE"
  ack covered
fi
if step stopped; then
  check "Stop Watching ends the stream" poll 20 sh -c "! kill -0 $WATCH_PID 2>/dev/null"
  check "phone.log says who stopped it" plog "ended: stopped on the iPhone"
  game 'location.replace("other.html")' >/dev/null
  sleep 2
  check "a frame that moved on is not read under its old address" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane eval '$P1' 1 --on phone --frame 'http://127.0.0.1:$SPORT/game.html' 2>&1 | grep -q 'moved to another address'"
  ack stopped
fi
ios_ui_finish feed
finish
