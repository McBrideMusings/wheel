#!/usr/bin/env bash
# Phone browser viewport: under the header, before the keyboard and after it closes, the page's
# `innerHeight` is its `100dvh` and it rests unscrolled; with the keyboard up from a field on the
# page, its visual viewport reaches the keyboard, leaving no band between them. Driven by
# WheelPhoneUITests/BrowserKeyboardUITests against this script's own wheeld.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

# A page that sizes a green box to its visual viewport, as a game that fits itself above the keyboard does.
SITE="$SCR/site"
mkdir -p "$SITE"
cat >"$SITE/index.html" <<'HTML'
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1"><title>fit</title>
<style>html,body{margin:0;height:100%;overflow:hidden;background:#c00}body{position:fixed;inset:0}#app{position:fixed;left:0;top:0;width:100%;height:100%;background:#0a0}input{margin:20px;font-size:16px}#dvh{position:fixed;width:1px;height:100dvh;visibility:hidden}</style>
<div id=app><input id=keys aria-label=keys></div><div id=dvh></div>
<script>
function fit() { var v = visualViewport; app.style.height = v.height + 'px'; app.style.transform = 'translate(' + v.offsetLeft + 'px,' + v.offsetTop + 'px)' }
visualViewport.addEventListener('resize', fit); visualViewport.addEventListener('scroll', fit); fit()
</script>
HTML
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SITE" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
trap 'kill "$SITE_PID" 2>/dev/null; ios_cleanup' EXIT
check "the page serves on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane kind "$P1" browser --page "http://localhost:$SPORT/index.html" >/dev/null
w pane focus "$P1" >/dev/null
peval() { w pane eval "$P1" "$1" --on phone 2>&1; }
VIEW='[innerHeight, visualViewport.height, visualViewport.offsetTop, scrollY].join(" ")'

# innerHeight equals 100dvh, with neither the page nor its visual viewport scrolled.
whole() { [ "$(peval '[innerHeight === dvh.offsetHeight, visualViewport.height === dvh.offsetHeight, visualViewport.offsetTop, scrollY].join(" ")')" = '"true true 0 0"' ]; }

ios_ui_start BrowserKeyboardUITests/testPageFillsTheRoomAboveTheKeyboard

if step loaded; then
  echo "keyboard down, innerHeight visualViewport.height offsetTop scrollY: $(peval "$VIEW")"
  check "under the header innerHeight is 100dvh and the page rests unscrolled" poll 10 whole
  ack loaded
fi
if step keyboard; then
  now="$(peval "$VIEW")"
  echo "keyboard up, innerHeight visualViewport.height offsetTop scrollY: $now"
  cat "$SHOTS/keyboard-frames.txt"
  plog "keyboard up, top"
  check "the web field's keyboard was seen up over a text field" poll 10 plog "keyboard up over a page field"
  grep "keyboard up, top" "$PLOG"
  top="$(grep -o 'keyboard up, top [0-9]*' "$PLOG" | tail -1 | awk '{print $4}')"
  webtop="$(awk '/^web/{print $2}' "$SHOTS/keyboard-frames.txt")"
  # The page's viewport starts under the status bar, which the app's debug route reports as covered. The page's offset
  # does not count as room taken: WebKit pushing the viewport down is the band this looks for.
  printf '%s state' "$P1" >"$(dirname "$PLOG")/toolbar-press"
  poll 10 plog "toolbar $P1: back="
  bar="$(grep "toolbar $P1: back=" "$PLOG" | tail -1 | sed -E 's/.*covered=([0-9]+),.*/\1/')"
  band="$(echo "$now" | awk -v top="$top" -v webtop="$webtop" -v bar="$bar" '{printf "%d", top - webtop - bar - $2}')"
  check "the page reaches the keyboard: band of $band pt (at most 2)" test "$band" -le 2 -a "$band" -ge -2
  peval 'document.activeElement.blur()' >/dev/null
  check "closing the keyboard was seen down" poll 10 plog "keyboard down"
  check "after the keyboard closes innerHeight is 100dvh and the page rests unscrolled" poll 10 whole
  ack keyboard
fi
ios_ui_finish keyboard
finish
