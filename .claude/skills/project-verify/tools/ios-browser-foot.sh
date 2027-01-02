#!/usr/bin/env bash
# Phone browser at the home indicator: a page with `viewport-fit=cover` reads the indicator's height as
# env(safe-area-inset-bottom) and still runs to the screen's foot, with the header shown and tucked; it reads 0 while
# a keyboard covers the foot, its own field's or the address field's. A page without viewport-fit
# reads 0, starts under the header and ends above the indicator. Driven by WheelPhoneUITests/BrowserFootUITests against this script's own wheeld.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`. ORIENTATION=landscape needs a build
# whose Info.plist allows it: the app itself is portrait only.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

ORIENTATION="${ORIENTATION:-portrait}"
# The indicator's height on an iPhone with one.
BAR=34; [ "$ORIENTATION" = landscape ] && BAR=20

SITE="$SCR/site"
mkdir -p "$SITE" "$SCR/proj"
page() { # page <file> <viewport extra> <foot>
  cat >"$SITE/$1" <<HTML
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1$2"><title>$1</title>
<style>body{margin:0;font:20px system-ui;background:#cde}#says{position:fixed;top:0;margin:12px;white-space:pre}input{font-size:16px;margin:150px 12px 0}
#tall{height:1600px;background:repeating-linear-gradient(#cde 0 40px,#bcd 40px 80px)}
#bar{position:fixed;left:0;right:0;bottom:0;background:#f80;padding-bottom:env(safe-area-inset-bottom)}#row,#last{padding:10px 12px 0;background:#fc8}
#top{position:fixed;visibility:hidden;height:env(safe-area-inset-top)}#bottom{position:fixed;visibility:hidden;height:env(safe-area-inset-bottom)}</style>
<div id=top></div><div id=bottom></div><input aria-label=keys><div id=tall></div>$3
<div id=says></div>
<script>
function read() { return [innerHeight, top_.offsetHeight, bottom_.offsetHeight].join(' ') }
var top_ = document.getElementById('top'), bottom_ = document.getElementById('bottom');
setInterval(function () { var v = read().split(' '); says.textContent = '$1\ninnerHeight ' + v[0] + '\ninset top ' + v[1] + '\ninset bottom ' + v[2] }, 100)
</script>
HTML
}
page cover.html ',viewport-fit=cover' '<div id=bar><div id=row>ROW</div></div>'
page auto.html '' '<div id=last>LAST</div>'
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SITE" >"$SCR/site.log" 2>&1 &
SITE_PID=$!
trap 'kill "$SITE_PID" 2>/dev/null; ios_cleanup' EXIT
check "the pages serve on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/cover.html"

S="$(w space new --dir "$SCR/proj")"
P="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane kind "$P" browser --page "http://localhost:$SPORT/cover.html" >/dev/null
peval() { w pane eval "$P" "$1" --on phone 2>&1; }
inset() { [ "$(peval 'read().split(" ")[2]')" = "\"$1\"" ]; }
press() { plog . ; printf '%s %s' "$P" "$1" >"$(dirname "$PLOG")/toolbar-press"; }
covered() { press state; sleep 1; grep "toolbar $P: back=" "$PLOG" | tail -1 | sed -E 's/.*covered=([0-9]+),.*/\1/'; }
foot() { awk -v n="$2" '{printf "%d", $n + 0.5}' "$SHOTS/foot-$1.txt"; }

# cover <state>: what the page is told, where its row stands and how far down it runs.
cover() {
  local got top; got="$(peval 'read()' | tr -d '"')"; top="$(covered)"
  echo "$1: innerHeight, inset top, inset bottom: $got; header covers $top; row ends at $(foot "$1" 1) of $(foot "$1" 2)"
  eq "$1: the page's bottom inset is the indicator's height" "$(echo "$got" | awk '{print $3}')" "$BAR"
  eq "$1: its row stands on the indicator" "$(foot "$1" 1)" "$(($(foot "$1" 2) - BAR))"
  eq "$1: the page runs to the screen's foot" "$(($(echo "$got" | awk '{printf "%d", $1}') + top))" "$(foot "$1" 2)"
}
auto() {
  echo "$1: innerHeight, inset top, inset bottom: $(peval 'read()'); LAST ends at $(foot "$1" 1) of $(foot "$1" 2)"
  check "$1: the page is told of no inset" inset 0
  eq "$1: scrolled to its end, its last line stands on the indicator" "$(foot "$1" 1)" "$(($(foot "$1" 2) - BAR))"
}
end() { peval 'scrollTo(0, 99999), String(scrollY)' >/dev/null; }

ios_ui_start BrowserFootUITests/testPageAtTheHomeIndicator WHEEL_ORIENTATION="$ORIENTATION"

if step cover-shown-set; then poll 10 inset "$BAR"; ack cover-shown-set; fi
if step cover-shown; then cover cover-shown; ack cover-shown; fi
if step cover-tucked-set; then press collapse; ack cover-tucked-set; fi
if step cover-tucked; then cover cover-tucked; press show; sleep 1; ack cover-tucked; fi
if step cover-keyboard-set; then ack cover-keyboard-set; fi
if step cover-keyboard; then
  check "the page's own keyboard covers the foot: inset 0" poll 10 inset 0
  peval 'document.activeElement.blur()' >/dev/null
  check "the keyboard gone, the inset is back" poll 10 inset "$BAR"
  ack cover-keyboard
fi
if step address-set; then ack address-set; fi
if step address; then
  echo "address field's keyboard up: innerHeight, inset top, inset bottom: $(peval 'read()')"
  check "the address field's keyboard covers the foot: inset 0" poll 10 inset 0
  ack address
fi
if step auto; then w pane page "$P" "http://localhost:$SPORT/auto.html" --on phone >/dev/null; ack auto; fi
if step auto-top-set; then ack auto-top-set; fi
if step auto-top; then
  eq "at its top, the page starts where the header ends" "$(foot auto-top 1)" \
    "$(($(peval 'String(Math.round(document.querySelector("input").getBoundingClientRect().bottom))' | tr -d '"') + $(covered)))"
  ack auto-top
fi
if step auto-shown-set; then end; ack auto-shown-set; fi
if step auto-shown; then auto auto-shown; ack auto-shown; fi
if step auto-tucked-set; then press collapse; sleep 1; end; ack auto-tucked-set; fi
if step auto-tucked; then auto auto-tucked; ack auto-tucked; fi
ios_ui_finish foot
finish
