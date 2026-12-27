#!/usr/bin/env bash
# Phone browser drags (wheel-zpa4.2.10.21): on a browser pane, left and right drags reach the page
# and never change pane or go back; the header and an agent page still change pane; a swipe up on the
# header and a scroll of a tall page tuck it; a tap on the pane's name opens the panel, whose bookmark
# opens its page. Then one page per rule for who gets a sideways drag, bare and in a cross-origin
# frame: a plain page passes it to the pager; `touch-action`, a row that can still scroll, a range
# input and `preventDefault` keep it; a page too busy to answer passes it on, and a late answer to one touch says
# nothing about the next. A frame's case listens
# on an element: WebKit lets no frame's `window` listener cancel a touch. Driven with
# real drags by WheelPhoneUITests/BrowserDragUITests against this script's own wheeld. At each step
# the test writes `$SYNC/step-<name>`; this script checks wheeld, the page and phone.log, then
# acknowledges.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
printf '[[bookmarks]]\ntitle = "Tall"\nurl = "http://localhost:%s/tall.html"\n' "$SPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

# A page that records how far a finger travels left and right, on the Mac's loopback.
SITE="$SCR/site"
mkdir -p "$SITE"
cat >"$SITE/index.html" <<'EOF'
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1"><title>board</title>
<style>html,body{margin:0;height:100%;touch-action:none}</style><h1>Board</h1>
<script>
window.left = 0; window.right = 0; var x0 = null;
addEventListener('pointerdown', function (e) { x0 = e.clientX });
addEventListener('pointermove', function (e) { if (x0 === null) return; var d = e.clientX - x0; if (d < 0) left = Math.max(left, -d); else right = Math.max(right, d) });
addEventListener('pointerup', function () { x0 = null });
</script>
EOF
cp "$SITE/index.html" "$SITE/two.html"
sed -i '' 's#<h1>Board</h1>#<h1>Board two</h1>#' "$SITE/two.html"
{ printf '<!doctype html><meta name=viewport content="width=device-width,initial-scale=1"><title>tall</title><h1>Tall</h1>'; for i in $(seq 1 200); do printf '<p>line %s</p>' "$i"; done; } >"$SITE/tall.html"
# One page per case of who gets a sideways drag, and each again inside a cross-origin frame.
python3 - "$SITE" <<'EOF'
import html, pathlib, sys
site = pathlib.Path(sys.argv[1])
head = '<!doctype html><meta name=viewport content="width=device-width,initial-scale=1">' \
    '<style>html,body{margin:0;height:100%;overflow:hidden}.fill{height:100%}.row{overflow-x:auto;height:100%}' \
    '.wide{width:1000%;height:100%}input,iframe{width:100%;height:100%;border:0;margin:0}</style>'
row = '<div class="row" id="row"><div class="wide">wide</div></div><script>row.scrollLeft = %s</script>'
cases = {
    'plain': '<p>plain</p>',
    'pany': '<div class="fill" style="touch-action:pan-y">pan-y</div>',
    'mid': row % 'row.scrollWidth / 2',
    'start': row % '0',
    'end': row % 'row.scrollWidth',
    # A thumb big enough that a drag from the middle of the screen lands on it.
    'range': '<style>input{-webkit-appearance:none}::-webkit-slider-thumb{-webkit-appearance:none;width:80px;height:400px;background:#46a}</style>'
        '<input type="range" id="range" min="0" max="100" value="50">',
    # Its top half keeps drags and answers a touch late.
    'late': '<div id="slow" style="height:50%;touch-action:none;background:#46a">slow</div><p>plain</p>'
        '<script>slow.addEventListener("touchstart", () => { const t = Date.now(); while (Date.now() - t < 150); }, {passive: true})</script>',
    'onstart': '<div class="fill">stops on touchstart</div><script>document.querySelector(".fill").addEventListener("touchstart", e => e.preventDefault(), {passive: false})</script>',
    'onmove': '<div class="fill">stops on touchmove</div><script>document.querySelector(".fill").addEventListener("touchmove", e => e.preventDefault(), {passive: false})</script>',
    'press': '<p style="font-size:40px">words to press and drag across the page words to press and drag across the page words to press and drag</p>',
    # The selected text ends at the middle of the screen, where the drag starts.
    'handle': '<div id="word" style="position:fixed;right:50%;top:calc(50% - 50px);font-size:60px;line-height:100px;white-space:nowrap">selected</div>'
        '<script>const r = document.createRange(); r.selectNodeContents(word); getSelection().addRange(r)</script>',
    'busy': '<p>busy</p><script>addEventListener("touchstart", () => { const t = Date.now(); while (Date.now() - t < 1500); })</script>',
}
for name, body in cases.items():
    (site / f'{name}.html').write_text(f'{head}<title>{name}</title>{body}')
    if name not in ('busy', 'press', 'handle', 'late'):
        inner = html.escape(head + body, quote=True)
        (site / f'frame-{name}.html').write_text(f'{head}<title>frame-{name}</title><iframe sandbox="allow-scripts" srcdoc="{inner}"></iframe>')
# A plain frame inside an element that keeps drags: the frame cannot see it, the page around it does.
plain = html.escape(head + cases['plain'], quote=True)
(site / 'frame-held.html').write_text(f'{head}<title>frame-held</title><div class="fill" style="touch-action:none"><iframe sandbox="allow-scripts" srcdoc="{plain}"></iframe></div>')
EOF
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SITE" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
trap 'kill "$SITE_PID" 2>/dev/null; ios_cleanup' EXIT
check "the page serves on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
w pane kind "$P1" browser --page "http://localhost:$SPORT/index.html" >/dev/null
w pane start "$P2" agent >/dev/null
w pane focus "$P1" >/dev/null

phone_pane() { w client ls --json | jq -r '.[].windows[] | select(.window=="phone") | .pane // "none"'; }
expect_phone() {
  local i
  for i in $(seq 1 20); do [ "$(phone_pane)" = "$2" ] && break; sleep 0.25; done
  eq "$1" "$(phone_pane)" "$2"
}
peval() { w pane eval "$P1" "$1" --on phone 2>&1; }
over() { local v; v="$(peval "$1")"; [ "${v%%.*}" -gt "$2" ] 2>/dev/null; }

ios_ui_start BrowserDragUITests/testBrowserKeepsSidewaysDrags

if step loaded; then
  check "the phone loads the browser page" poll 30 plog "browser pane $P1 loaded"
  w pane page "$P1" "http://localhost:$SPORT/two.html" --on phone >/dev/null
  check "the phone moved to /two.html, so there is a page to go back to" poll 20 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane dom '$P1' h1 --on phone 2>&1)\" = '<h1>Board two</h1>' ]"
  expect_phone "the phone shows the browser pane $P1" "$P1"
  ack loaded
fi
if step dragged-left; then
  expect_phone "a right-to-left drag on the page left the phone on $P1" "$P1"
  check "the page saw the finger travel left more than 100 px (window.left = $(peval window.left))" over window.left 100
  ack dragged-left
fi
if step dragged-from-edge; then
  expect_phone "a drag from the left edge left the phone on $P1" "$P1"
  check "the page saw the finger travel right more than 100 px (window.right = $(peval window.right))" over window.right 100
  check "the edge drag did not go back: the page is still /two.html" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane where '$P1' --on phone 2>&1 | grep -q 'two.html'"
  ack dragged-from-edge
fi
if step top-bar; then
  expect_phone "a drag along the header moved the phone to $P2" "$P2"
  check "phone.log has the header drag's page change" plog "page $P2: keyboard"
  ack top-bar
fi
if step agent-swipe; then
  expect_phone "a swipe on the agent page moved the phone back to $P1" "$P1"
  ack agent-swipe
fi
if step tucked; then
  check "phone.log has the swipe's tuck" plog "browser pane $P1 bars collapsed by swipe"
  check "the swipe started on the name and opened nothing: the page is still /two.html" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane where '$P1' --on phone 2>&1 | grep -q 'two.html'"
  ack tucked
fi
if step panel; then
  check "phone.log has the label's tap" plog "browser pane $P1 bars shown by tap"
  check "the panel got the pane's one bookmark" poll 20 plog "pane $P1: 1 bookmarks"
  ack panel
fi
if step tall; then
  check "phone.log has the bookmark's tap" plog "browser pane $P1 bookmark 0 opened"
  check "the bookmark took the phone to the tall page" poll 20 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' pane dom '$P1' h1 --on phone 2>&1)\" = '<h1>Tall</h1>' ]"
  sleep 1
  ack tall
fi
if step scrolled-down; then
  check "phone.log has the scroll's tuck" plog "browser pane $P1 bars collapsed by scroll"
  ack scrolled-down
fi
if step scrolled-up; then
  check "phone.log has the scroll up's return" plog "browser pane $P1 bars shown by scroll"
  ack scrolled-up
fi
# Each case page: the phone goes there, then the test drags on it.
page_is() { [ "$(peval document.title | tr -d '"')" = "$1" ]; }
for c in press handle late plain pany mid start end range onstart onmove frame-plain frame-pany frame-mid frame-start frame-end \
         frame-range frame-onstart frame-onmove frame-held busy; do
  if step "case-$c"; then
    w pane page "$P1" "http://localhost:$SPORT/$c.html" --on phone >/dev/null
    check "the phone is on the $c page" poll 20 page_is "$c"
    sleep 1
    ack "case-$c"
  fi
  if step "done-$c"; then
    case "$c" in
      mid) eq "the row scrolled under the finger" "$(peval 'row.scrollLeft > 0')" true ;;
      range)
        v="$(peval range.value | tr -d '"')"
        check "the drags moved the range input, the last one rightwards (value $v)" test "$v" -gt 60 ;;
    esac
    ack "done-$c"
  fi
done
ios_ui_finish browser-drag
finish
