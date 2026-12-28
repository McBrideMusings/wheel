#!/bin/bash
# Check wheel-4xon.3: a page that loads .wheel/links.js opens a link to a file in its own folder
# in a new browser pane, as a file page, and stays where it was.
# A throwaway wheeld and the hidden GPUI app (never shown, never focused); each click is a real
# click() in the web pane's WKWebView through the app's /web/eval.
# Case 1: an HTML artifact's link to sub/notes.txt opens a browser pane at that file; the page stays.
# Case 2: a link to a place on the page (#below) opens no pane.
# Case 3: a markdown post's link to a file the post holds opens it in a browser pane (wheel-3qew).
# Case 4: a link to an HTML file in the folder (which could run script with a file page's whole-disk
#         read) opens no pane; the page follows it in its own pane, confined to the folder.
#
#   tools/gpui-page-links.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/page-links}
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
mkdir -p "$T/support" "$T/logs" "$T/proj" "$T/postsrc"
: > "$T/machine.toml"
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
SITE=$(w artifact new site --space "$SPACE")
mkdir -p "$SITE/sub"
echo "the notes" > "$SITE/sub/notes.txt"
echo "<p id=other>other page</p>" > "$SITE/other.html"
cat > "$SITE/index.html" <<'HTML'
<!doctype html><title>links</title>
<a id="file" href="sub/notes.txt">notes</a>
<a id="anchor" href="#below">below</a>
<a id="html" href="other.html">other</a>
<p id="below">below</p>
<script src=".wheel/links.js"></script>
HTML
w artifact builtin install markdown > "$T/builtin.txt" 2>&1
printf '# Post\n\n[the notes](notes.txt)\n' > "$T/postsrc/index.md"
echo "post notes" > "$T/postsrc/notes.txt"
( cd "$T/postsrc" && env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" \
  artifact new post --space "$SPACE" --renderer markdown index.md notes.txt ) > "$T/post.txt" 2>&1
POST_DIR="$T/proj/.wheel/artifacts/post"
w pane kind "$PANE" web --artifact site > /dev/null
POST_PANE=$(w pane split "$PANE" down)
w pane kind "$POST_PANE" web --artifact post > /dev/null
echo "space $SPACE: site pane $PANE, post pane $POST_PANE ($POST_DIR)"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# eval <pane> <js>: the script's result in the pane's page, as the debug server's JSON.
evaljs() {
  python3 -c 'import json,sys; print(json.dumps({"pane": sys.argv[1], "js": sys.argv[2]}))' "$1" "$2" > "$T/eval.json"
  curl -s -m 10 -H "$AUTH" -X POST --data-binary @"$T/eval.json" "http://127.0.0.1:$DEBUG/web/eval" 2>/dev/null
}
# wait_eval <pane> <js> <want>: retry until the result holds <want>.
wait_eval() {
  for _ in $(seq 1 75); do
    out=$(evaljs "$1" "$2")
    case "$out" in *"$3"*) echo "$out"; return 0 ;; esac
    sleep 0.2
  done
  echo "$out"
  return 1
}
browsers() { w pane ls | awk -v s="$SPACE" '$1 == s && $3 == "browser" {print $2}'; }
page_of() { w pane where "$1" 2>&1 | cut -f1; }

ready='document.readyState + " " + (window.wheelLinks === true) + " " + location.pathname'
wait_eval "$PANE" "$ready" "complete true" > "$T/ready-site.txt" || fail "site page never loaded links.js: $(cat "$T/ready-site.txt")"

# Case 1
evaljs "$PANE" 'document.getElementById("file").click(); "clicked"' > /dev/null
for _ in $(seq 1 50); do [ -n "$(browsers)" ] && break; sleep 0.2; done
OPENED=$(browsers | head -1)
WANT="file://$(cd "$SITE" && pwd -P)/sub/notes.txt"
if [ -n "$OPENED" ] && [ "$(page_of "$OPENED")" = "$WANT" ]; then pass "1 file link opened browser pane $OPENED at $WANT"
else fail "1 file link: browser panes [$(browsers | tr '\n' ' ')], page $( [ -n "$OPENED" ] && page_of "$OPENED"), wanted $WANT"; fi
STAYED=$(evaljs "$PANE" 'location.pathname')
case "$STAYED" in *"/artifacts/$PANE/"\"*|*"/artifacts/$PANE/index.html"*) pass "1 the page stayed: $STAYED" ;; *) fail "1 the page moved: $STAYED" ;; esac

# Case 2
before=$(browsers | wc -l | tr -d ' ')
evaljs "$PANE" 'document.getElementById("anchor").click(); "clicked"' > /dev/null
sleep 1
after=$(browsers | wc -l | tr -d ' ')
if [ "$before" = "$after" ]; then pass "2 anchor link opened no pane ($after browser pane(s))"; else fail "2 anchor link: $before -> $after browser panes"; fi

# Case 3
wait_eval "$POST_PANE" 'document.readyState + " " + (window.wheelLinks === true) + " " + !!document.querySelector("main a")' "complete true true" > "$T/ready-post.txt" \
  || fail "3 post never drew its link: $(cat "$T/ready-post.txt")"
before=$(browsers)
evaljs "$POST_PANE" 'document.querySelector("main a").click(); "clicked"' > /dev/null
NEW=""
for _ in $(seq 1 50); do
  NEW=$(comm -13 <(echo "$before" | sort) <(browsers | sort) | head -1)
  [ -n "$NEW" ] && break
  sleep 0.2
done
WANT="file://$(cd "$POST_DIR" && pwd -P)/notes.txt"
if [ -n "$NEW" ] && [ "$(page_of "$NEW")" = "$WANT" ]; then pass "3 post's file link opened browser pane $NEW at $WANT"
else fail "3 post's file link: new pane [$NEW] page $( [ -n "$NEW" ] && page_of "$NEW"), wanted $WANT"; fi
STAYED=$(evaljs "$POST_PANE" '!!document.querySelector("main h1")')
case "$STAYED" in *true*) pass "3 the post stayed drawn" ;; *) fail "3 the post is gone: $STAYED" ;; esac

# Case 4
before=$(browsers | wc -l | tr -d ' ')
evaljs "$PANE" 'document.getElementById("html").click(); "clicked"' > /dev/null
if wait_eval "$PANE" 'location.pathname' "/artifacts/$PANE/other.html" > "$T/case4.txt"; then
  after=$(browsers | wc -l | tr -d ' ')
  if [ "$before" = "$after" ]; then pass "4 HTML link opened no pane and followed in place: $(cat "$T/case4.txt")"
  else fail "4 HTML link: $before -> $after browser panes"; fi
else fail "4 HTML link did not follow in place: $(cat "$T/case4.txt")"; fi

curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/after.png" > /dev/null
w pane ls > "$T/panes.txt"
cat "$T/panes.txt"
echo "snapshot $T/after.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
