#!/bin/bash
# Check `wheel pane observe|click|type|set|key|scroll` on browser panes with no window shown. A
# throwaway wheeld holds space A (the one the hidden GPUI app's window shows, with a terminal and a
# browser pane on a fixture page) and space B (no window shows it; a browser pane on the same page).
# BROWSER_C is a backgrounded pane of space A; each of A and C gets the check; B, which no client shows, must be refused as `eval` is.
# For each browser pane the check
#   1. observes: the button, the field and the link are listed with `<snapshot>:<k>` ids, roles and
#      labels, and the page's text is returned;
#   2. clicks the button: the page's own handler saw a click with isTrusted true (a real event);
#   3. types into the field, sets it over, presses Backspace and Enter;
#   4. scrolls the page by 0,500;
#   5. clicks an id from the earlier snapshot after a new observe: refused as stale_snapshot, and an
#      id nothing has: unknown_element.
# The app is started hidden (WHEEL_HIDDEN=1): no window shows, no focus moves.
#
#   .claude/skills/project-verify/tools/browser-drive.sh [path to a Wheel*.app holding Contents/MacOS/Wheel]
#   default: clients/gpui/target/app/Wheel Dev.app (build it with `python3 clients/gpui/tools/build.py dev`)
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
set -u
ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${BD_DIR:-/private/tmp/claude/wheel/browser-drive}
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

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/a" "$T/b"
cat > "$T/b/page.html" <<'HTML'
<!doctype html><title>drive fixture</title>
<style>body{margin:16px;font:16px sans-serif}</style>
<button id="go">Press me</button> <a href="#more">More info</a>
<p><label for="name">Your name</label> <input id="name"></p>
<p id="out"></p>
<div style="height:3000px">tall</div>
<script>
var log = [];
function show() { document.getElementById("out").textContent = log.join("|"); }
document.getElementById("go").addEventListener("click", function (e) { log.push("click:" + e.isTrusted); show(); });
document.getElementById("name").addEventListener("keydown", function (e) { log.push("kd:" + e.key + ":" + e.isTrusted); show(); });
</script>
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
TERM_A=$(w pane ls | awk -v s="$SPACE_A" '$1 == s {print $2; exit}')
BROWSER_B=$(w pane ls | awk -v s="$SPACE_B" '$1 == s {print $2; exit}')
w pane kind "$TERM_A" terminal > /dev/null
BROWSER_A=$(w pane split "$TERM_A" right)
w pane kind "$BROWSER_A" browser --page "file://$T/b/page.html" > /dev/null
w pane kind "$BROWSER_B" browser --page "file://$T/b/page.html" > /dev/null
echo "space A $SPACE_A: terminal $TERM_A, browser $BROWSER_A; space B $SPACE_B (no window): browser $BROWSER_B"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE_A" \
  "$APP/Contents/MacOS/Wheel" --space "$SPACE_A" > "$T/app.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  w client ls 2>&1 | grep -q "space $SPACE_A " && break
  sleep 0.2
done

# `jq`-free reads of observe's JSON.
elem() { python3 -c 'import json,sys
d = json.load(sys.stdin)
for e in d["elements"]:
    if e["role"] == sys.argv[1] and sys.argv[2] in e["label"]:
        print(e["id"]); break' "$1" "$2"; }
field() { python3 -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }

drive() { # pane name
  local P=$1 N=$2 seen=""
  for _ in $(seq 1 100); do
    case "$(w pane where "$P" 2>&1)" in *"drive fixture"*) break ;; esac
    sleep 0.2
  done
  seen=$(w pane observe "$P" 2>&1)
  local button field_id link
  button=$(echo "$seen" | elem button "Press me")
  field_id=$(echo "$seen" | elem textbox "Your name")
  link=$(echo "$seen" | elem link "More info")
  echo "$N observe: button $button, field $field_id, link $link"
  [ -n "$button" ] && [ -n "$field_id" ] && [ -n "$link" ] && pass "1 $N observe lists the button, the field and the link" || { fail "1 $N observe: $seen"; return; }
  has "1 $N observe returns the page text" "$(echo "$seen" | field text)" "Press me"

  w pane click "$P" "$button" > "$T/click.out" 2>&1 || fail "2 $N click: $(cat "$T/click.out")"
  sleep 0.3
  has "2 $N the page saw a trusted click" "$(w pane eval "$P" 'document.getElementById("out").textContent')" "click:true"

  w pane type "$P" "$field_id" "Hi" > "$T/type.out" 2>&1 || fail "3 $N type: $(cat "$T/type.out")"
  sleep 0.3
  eq "3 $N type puts the text in the field" "$(w pane eval "$P" 'document.getElementById("name").value')" '"Hi"'
  w pane set "$P" "$field_id" "Bob" > "$T/set.out" 2>&1 || fail "3 $N set: $(cat "$T/set.out")"
  sleep 0.3
  eq "3 $N set replaces what the field held" "$(w pane eval "$P" 'document.getElementById("name").value')" '"Bob"'
  w pane key "$P" Backspace --element "$field_id" > /dev/null 2>&1
  sleep 0.3
  eq "3 $N Backspace deletes one character" "$(w pane eval "$P" 'document.getElementById("name").value')" '"Bo"'
  w pane key "$P" Enter --element "$field_id" > /dev/null 2>&1
  sleep 0.3
  has "3 $N the field saw a trusted Enter" "$(w pane eval "$P" 'document.getElementById("out").textContent')" "kd:Enter:true"

  w pane scroll "$P" 0,500 > /dev/null 2>&1
  sleep 0.3
  eq "4 $N scroll moves the page 500px" "$(w pane eval "$P" 'Math.round(window.scrollY)')" "500"

  local again old
  old=$button
  seen=$(w pane observe "$P" 2>&1)
  expect=$(echo "$seen" | field snapshot)
  has "5 $N a new observe advances the snapshot" "$old" "$((expect - 1)):"
  has "5 $N a click on the old snapshot's id is stale_snapshot" "$(w pane click "$P" "$old" 2>&1)" "stale_snapshot"
  has "5 $N an id nothing has is unknown_element" "$(w pane click "$P" "$expect:9999" 2>&1)" "unknown_element"
}

BROWSER_C=$(w pane split "$BROWSER_A" down)
w pane kind "$BROWSER_C" browser --page "file://$T/b/page.html" > /dev/null
w pane background "$BROWSER_C" > /dev/null
BROWSER_D=$(w pane split "$BROWSER_A" down)
w pane kind "$BROWSER_D" browser --page "file://$T/b/page.html" > /dev/null
w pane pop "$BROWSER_D" > /dev/null
drive "$BROWSER_A" "A (grid pane, hidden window)"
drive "$BROWSER_D" "D (popped-out pane)"
has "6 a backgrounded pane, which no client draws, is refused as eval is" "$(w pane observe "$BROWSER_C" 2>&1)" "no connected client shows pane"
has "6 a pane in a space no window shows is refused, as eval is" "$(w pane observe "$BROWSER_B" 2>&1)" "no connected client shows pane"

echo
[ "$FAILS" = 0 ] && echo "browser-drive: all passed" || echo "browser-drive: $FAILS failed"
exit "$FAILS"
