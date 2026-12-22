#!/bin/bash
# Check that `wheel pane shot` and `wheel pane record` picture a web page no window shows as a
# visible page (clients/gpui/src/appkit/capture.rs): its animations run while it is pictured, it
# draws at its screen's pixel density, a recording of a page that draws one colour fails instead of
# writing that movie, and `--composite` pictures the layers the compositor draws. A throwaway
# wheeld holds three spaces, each with a browser pane on a page whose orange box slides 300 px a
# second over #2d2936 and which records its visibility, pixel density and animation frames in `seen`:
#   A: the space the hidden app's window shows (the window itself is never shown, so WebKit counts
#      the page hidden);
#   B: the space the window showed first and then left, so its page stays open in a hidden slot;
#   C: a space no window ever showed: `pane shot` draws it alone, and `pane record` is refused.
# For A and B the check
#   1. reads `document.visibilityState` as hidden before any picture;
#   2. takes two shots 400 ms apart: the box is in two places;
#   3. reads `seen`: the page saw itself visible and ran animation frames while pictured, and reads
#      hidden again afterwards;
#   4. the shot is the page's width at the pixel density the page saw;
#   5. `shot --composite` holds the box;
#   6. `record --seconds 2` and `record --composite --seconds 2` write movies whose frames at 0.3 s
#      and 1.1 s put the box in two places (read back with ffmpeg);
#   7. the page switched to one colour: `record` fails with "one solid colour" and writes no file.
# The app's log then holds a `capture: page … held in a holding window` and a `released` line.
# The app is started hidden (WHEEL_HIDDEN=1): no window shows, no focus moves. Host tools: python3, ffmpeg.
#
#   .claude/skills/project-verify/tools/unseen-capture.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
#   default: clients/gpui/target/app/Wheel Dev.app (build it with `python3 clients/gpui/tools/build.py dev`)
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${UC_DIR:-/private/tmp/claude/wheel/unseen-capture}
command -v ffmpeg > /dev/null || { echo "unseen-capture needs ffmpeg"; exit 2; }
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
eq() { [ "$2" = "$3" ] && pass "$1" || fail "$1: expected [$3], got [$2]"; }
has() { case "$2" in *"$3"*) pass "$1" ;; *) fail "$1: [$3] not in [$2]" ;; esac; }
probe() { python3 "$HERE/png-probe.py" "$@"; }
field() { python3 -c 'import json,sys; v = json.load(sys.stdin)[sys.argv[1]]; print("" if v is None else v)' "$1"; }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/a" "$T/b" "$T/c" "$T/out"
cat > "$T/moving.html" <<'HTML'
<!doctype html><html><meta charset="utf-8"><title>moving fixture</title>
<style>html,body{margin:0;height:100%;background:#2d2936}#box{position:absolute;top:20px;left:0;width:60px;height:60px;background:#ff8000;animation:slide 1s linear infinite}@keyframes slide{from{left:0}to{left:300px}}</style>
<div id="box"></div>
<script>window.seen={frames:0,states:[document.visibilityState+' '+devicePixelRatio]};
document.addEventListener('visibilitychange',function(){seen.states.push(document.visibilityState+' '+devicePixelRatio)});
(function frame(){seen.frames++;requestAnimationFrame(frame)})();</script></html>
HTML

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --usage-fixture "$NO_USAGE" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

SPACE_A=$(w space new --dir "$T/a")
SPACE_B=$(w space new --dir "$T/b")
SPACE_C=$(w space new --dir "$T/c")
first_pane() { w pane ls | awk -v s="$1" '$1 == s {print $2; exit}'; }
BROWSER_A=$(first_pane "$SPACE_A")
BROWSER_B=$(first_pane "$SPACE_B")
BROWSER_C=$(first_pane "$SPACE_C")
for P in "$BROWSER_A" "$BROWSER_B" "$BROWSER_C"; do w pane kind "$P" browser --page "file://$T/moving.html" > /dev/null; done
echo "A $SPACE_A browser $BROWSER_A; B $SPACE_B browser $BROWSER_B; C $SPACE_C browser $BROWSER_C"

# The window shows B first, so B's page opens, then A: B's page stays open in a hidden slot.
env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE_B" WHEEL_APPLOG_DIR="$T/applog" \
  "$APP/Contents/MacOS/Wheel" --space "$SPACE_B" > "$T/app.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  w client ls 2>&1 | grep -q "space $SPACE_B " && break
  sleep 0.2
done
loaded() { for _ in $(seq 1 100); do case "$(w pane where "$1" 2>&1)" in *"moving fixture"*) return 0 ;; esac; sleep 0.2; done; return 1; }
loaded "$BROWSER_B" && pass "0 B's page loaded while its space was shown" || fail "0 B's page never loaded"
w space focus "$SPACE_A" > /dev/null
for _ in $(seq 1 100); do
  w client ls 2>&1 | grep -q "space $SPACE_A " && break
  sleep 0.2
done
loaded "$BROWSER_A" && pass "0 A's page loaded" || fail "0 A's page never loaded"

check() { # pane name
  local P=$1 N=$2 o="$T/out/$2"
  eq "1 $N reads hidden before any picture" "$(w pane eval "$P" 'document.visibilityState')" '"hidden"'
  local before
  before=$(w pane eval "$P" 'seen.frames')
  w pane shot "$P" "$o-a.png" > /dev/null 2>&1 || fail "2 $N first shot"
  sleep 0.4
  w pane shot "$P" "$o-b.png" > /dev/null 2>&1 || fail "2 $N second shot"
  local seen after frames visible scale width
  seen=$(w pane eval "$P" 'JSON.stringify(seen)' | python3 -c 'import json,sys; print(json.load(sys.stdin))')
  after=$(w pane eval "$P" 'document.visibilityState')
  frames=$(echo "$seen" | python3 -c 'import json,sys; print(json.load(sys.stdin)["frames"])')
  visible=$(echo "$seen" | python3 -c 'import json,sys; print(next((s for s in json.load(sys.stdin)["states"] if s.startswith("visible ")), ""))')
  echo "$N seen: $seen"
  [ -n "$visible" ] && pass "3 $N saw itself visible while pictured ($visible)" || fail "3 $N never saw itself visible: $seen"
  [ "$((frames - before))" -gt 3 ] && pass "3 $N ran $((frames - before)) animation frames across two shots" || fail "3 $N ran $((frames - before)) animation frames"
  eq "3 $N reads hidden again afterwards" "$after" '"hidden"'
  scale=${visible#visible }
  width=$(w pane eval "$P" 'innerWidth')
  local row a b
  row=$(python3 -c "print(int(50 * float('${scale:-1}')))")
  a=$(probe "$o-a.png" --row "$row")
  b=$(probe "$o-b.png" --row "$row")
  echo "$N shots: $a $b"
  eq "4 $N the shot is the page's width at ${scale}x" "$(echo "$a" | field width)" "$(python3 -c "print(round($width * float('${scale:-1}')))")"
  local xa xb
  xa=$(echo "$a" | field box)
  xb=$(echo "$b" | field box)
  [ -n "$xa" ] && [ -n "$xb" ] && [ "$xa" != "$xb" ] && pass "2 $N the box moved between the shots ($xa then $xb)" || fail "2 $N the box: $xa then $xb"
  w pane shot "$P" "$o-composite.png" --composite > "$T/composite.out" 2>&1 || fail "5 $N composite shot: $(cat "$T/composite.out")"
  local c
  c=$(probe "$o-composite.png" --row "$row" 2>&1)
  echo "$N composite: $c"
  [ -n "$(echo "$c" | field box 2>/dev/null)" ] && pass "5 $N the compositor's picture holds the box" || fail "5 $N composite: $c"
  local kind printed f1 f2
  for kind in snapshots composite; do
    local flag=()
    [ "$kind" = composite ] && flag=(--composite)
    printed=$(w pane record "$P" "$o-$kind.mp4" --seconds 2 ${flag[@]+"${flag[@]}"} 2>&1)
    echo "$N record $kind: $printed"
    ffmpeg -v error -y -ss 0.3 -i "$o-$kind.mp4" -frames:v 1 "$o-$kind-1.png" && ffmpeg -v error -y -ss 1.1 -i "$o-$kind.mp4" -frames:v 1 "$o-$kind-2.png"
    f1=$(probe "$o-$kind-1.png" --row "$row" | field box)
    f2=$(probe "$o-$kind-2.png" --row "$row" | field box)
    [ -n "$f1" ] && [ -n "$f2" ] && [ "$f1" != "$f2" ] && pass "6 $N $kind movie: the box at $f1 then $f2" || fail "6 $N $kind movie: the box at [$f1] then [$f2] ($printed)"
  done
  w pane eval "$P" 'document.body.innerHTML = ""; "cleared"' > /dev/null
  printed=$(w pane record "$P" "$o-still.mp4" --seconds 1 2>&1)
  has "7 $N a recording of one colour fails" "$printed" "one solid colour"
  [ ! -e "$o-still.mp4" ] && pass "7 $N and writes no file" || fail "7 $N wrote $o-still.mp4"
}

check "$BROWSER_A" "A"
check "$BROWSER_B" "B"
w pane shot "$BROWSER_C" "$T/out/C.png" > "$T/c.out" 2>&1 || fail "C shot: $(cat "$T/c.out")"
C=$(probe "$T/out/C.png" --row 100)
echo "C: $C"
[ -n "$(echo "$C" | field box)" ] && pass "8 C, drawn alone, shows the box" || fail "8 C: $C"
has "8 C, which no window has open, cannot be recorded" "$(w pane record "$BROWSER_C" "$T/out/C.mp4" --seconds 1 2>&1)" "no connected client shows pane"
sleep 1
CAPTURE_LOG=$(grep -rh "capture: page" "$T/applog" 2>/dev/null)
echo "$CAPTURE_LOG" | tail -2
has "9 the app log has a hold in a holding window" "$CAPTURE_LOG" "held in a holding window"
has "9 and its release" "$CAPTURE_LOG" "released"

echo
[ "$FAILS" = 0 ] && echo "unseen-capture: all passed" || echo "unseen-capture: $FAILS failed"
exit "$FAILS"
