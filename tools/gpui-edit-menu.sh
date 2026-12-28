#!/bin/bash
# Check wheel-rkbye: the Edit menu's Select All, Undo and Redo reach an artifact page.
# A throwaway wheeld and the hidden GPUI app (never shown, never focused); each menu item is sent
# as AppKit sends it from the key window (the debug server's /native `menu_key` op), and the page
# is read with /web/eval.
# Case 1: ⌘A on an artifact page with no field focused selects the whole page's text.
# Case 2: ⌘A in a textarea on the page selects all of its text (0 to 11 of "hello world").
# Case 3: ⌘Z takes back an insert typed into the textarea, and ⇧⌘Z puts it back.
# Undo and Redo while GPUI's own view holds the keyboard are not driven here: the hidden app runs
# GPUI headless, which installs no app delegate for any GPUI menu item to reach.
#
#   tools/gpui-edit-menu.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/edit-menu}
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
SITE=$(w artifact new page --space "$SPACE")
cat > "$SITE/index.html" <<'HTML'
<!doctype html><title>edit menu</title>
<p id="words">The quick brown fox</p>
<textarea id="area"></textarea>
HTML
w pane kind "$PANE" web --artifact page > /dev/null
echo "space $SPACE: page pane $PANE"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

evaljs() {
  python3 -c 'import json,sys; print(json.dumps({"pane": sys.argv[1], "js": sys.argv[2]}))' "$1" "$2" > "$T/eval.json"
  curl -s -m 10 -H "$AUTH" -X POST --data-binary @"$T/eval.json" "http://127.0.0.1:$DEBUG/web/eval" 2>/dev/null
}
native() { curl -s -m 10 -H "$AUTH" -X POST --data-binary "$1" "http://127.0.0.1:$DEBUG/native" 2>/dev/null; }
wait_eval() {
  for _ in $(seq 1 75); do
    out=$(evaljs "$1" "$2")
    case "$out" in *"$3"*) echo "$out"; return 0 ;; esac
    sleep 0.2
  done
  echo "$out"
  return 1
}
AREA='(() => { const t = document.getElementById("area"); return [t.value, t.selectionStart, t.selectionEnd].join("|"); })()'

wait_eval "$PANE" 'document.readyState' "complete" > "$T/ready.txt" || fail "the page never loaded: $(cat "$T/ready.txt")"
native "{\"op\":\"focus\",\"pane\":\"$PANE\"}" > /dev/null
sleep 0.3

# Case 1
evaljs "$PANE" 'document.activeElement.blur(); getSelection().removeAllRanges(); "cleared"' > /dev/null
SENT=$(native '{"op":"menu_key","key":"a"}')
sleep 0.3
SEL=$(evaljs "$PANE" 'getSelection().toString()')
echo "case 1 menu: $SENT selection: $SEL"
case "$SENT" in *'"target":"WKWebView"'*) ;; *) fail "1 Select All did not go to the web view: $SENT" ;; esac
case "$SEL" in *"The quick brown fox"*) pass "1 Select All selected the page's text" ;; *) fail "1 the page's selection after Select All: $SEL" ;; esac

# Case 2
evaljs "$PANE" '(() => { const t = document.getElementById("area"); t.value = "hello world"; t.focus(); t.setSelectionRange(0, 0); return document.activeElement.id; })()' > /dev/null
native '{"op":"menu_key","key":"a"}' > /dev/null
sleep 0.3
OUT=$(evaljs "$PANE" "$AREA")
case "$OUT" in *'hello world|0|11'*) pass "2 Select All in the textarea selected 0 to 11: $OUT" ;; *) fail "2 the textarea after Select All: $OUT" ;; esac

# Case 3
evaljs "$PANE" '(() => { const t = document.getElementById("area"); t.setSelectionRange(11, 11); document.execCommand("insertText", false, "!"); return t.value; })()' > /dev/null
UNDO=$(native '{"op":"menu_key","key":"z"}')
sleep 0.3
AFTER_UNDO=$(evaljs "$PANE" "$AREA")
REDO=$(native '{"op":"menu_key","key":"z","shift":true}')
sleep 0.3
AFTER_REDO=$(evaljs "$PANE" "$AREA")
echo "case 3 undo: $UNDO -> $AFTER_UNDO; redo: $REDO -> $AFTER_REDO"
case "$AFTER_UNDO" in *'"hello world|'*) pass "3 Undo took the insert back: $AFTER_UNDO" ;; *) fail "3 after Undo: $AFTER_UNDO ($UNDO)" ;; esac
case "$AFTER_REDO" in *'"hello world!|'*) pass "3 Redo put it back: $AFTER_REDO" ;; *) fail "3 after Redo: $AFTER_REDO ($REDO)" ;; esac

curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/after.png" > /dev/null
echo "snapshot $T/after.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
