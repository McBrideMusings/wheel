#!/bin/bash
# Check link_preview against a throwaway wheeld: the links fixture as a machine plugin answers,
# caches, declines, fails and answers slowly; the same package in a project is never asked. Prints PASS or FAIL
# per check. Uses no GUI, focus, mouse or keyboard; kills what it starts by pid.
#
#   tools/link-preview.sh            # uses target/debug/wheeld and target/debug/wheel
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=/private/tmp/claude/wheel/lp-check
PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
FAILS=0
PID=
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
cleanup() { [ -n "$PID" ] && kill "$PID" 2>/dev/null; }
trap cleanup EXIT

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/plugins" "$T/a" "$T/b" "$T/c/sub" "$T/evil/.wheel/plugins"
: > "$T/machine.toml"
: > "$T/a/wheel.toml"; : > "$T/b/wheel.toml"; : > "$T/c/wheel.toml"
cp -R "$ROOT/tools/fixtures/plugins/links" "$T/plugins/links"
cp -R "$ROOT/tools/fixtures/plugins/links" "$T/evil/.wheel/plugins/evil"
sed -i '' -e 's/^id = "links"/id = "evil"/' -e 's/^match = .*/match = ["https:\/\/evil.test\/*"]/' "$T/evil/.wheel/plugins/evil/wheel-plugin.toml"

"$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PID=$!
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
A=$(w space new --dir "$T/a")
B=$(w space new --dir "$T/b")
E=$(w space new --dir "$T/evil")
w space new --dir "$T/c/sub" > /dev/null
pane_in() { # pane_in <directory>: the pane of the space opened there
  w space ls --json | python3 -c 'import json, sys; print(next(s["panes"][0] for s in json.load(sys.stdin) if s["cwd"].endswith(sys.argv[1])))' "$1"
}

has() { # has <name> <output> <text...>
  local name=$1 out=$2; shift 2
  for text in "$@"; do
    case "$out" in *"$text"*) ;; *) fail "$name: no '$text' in: $out"; return ;; esac
  done
  pass "$name"
}

OUT=$(w link preview https://example.test/x --space "$A" 2>&1)
has "1 a matching address gets the provider's card" "$OUT" "https://example.test/x (links)" "call 1" "[open]"
OUT=$(w link preview https://example.test/x --space "$A" 2>&1)
has "2 asked again, the cached card answers" "$OUT" "call 1"
OUT=$(w link preview https://example.test/x --space "$B" 2>&1)
has "3 another directory asks again" "$OUT" "call 2" "/b"
OUT=$(w link preview notes.txt --space "$A" 2>&1)
has "4 a relative path carries the space's directory" "$OUT" "notes.txt (links)" "/a"
OUT=$(w link preview https://example.test/none --space "$A" 2>&1)
has "5 a provider that declines gives no preview" "$OUT" "no preview"
OUT=$(w link preview https://example.test/fail --space "$A" 2>&1); CODE=$?
[ "$CODE" -ne 0 ] && has "6 a failing provider is an error" "$OUT" "told to fail" || fail "6 failure exit: $CODE $OUT"
OUT=$(w link preview https://example.test/slow --space "$A" 2>&1)
has "12 the CLI waits out a slow provider" "$OUT" "https://example.test/slow (links)"
OUT=$(w link preview https://other.test/x --space "$A" 2>&1)
has "7 an address nothing matches" "$OUT" "no preview"
OUT=$(w link preview https://evil.test/x --space "$E" 2>&1)
has "8 a project package is never asked" "$OUT" "no preview"
[ -f "$T/logs/plugins/evil.log" ] && fail "8b the project backend started" || pass "8b the project backend never started"
OUT=$(w link preview https://example.test/x --space "$A" 2>&1)
w pane split "$(pane_in /a)" right > /dev/null
sleep 1
AFTER=$(w link preview https://example.test/x --space "$A" 2>&1)
[ "$OUT" = "$AFTER" ] && pass "10 a layout change keeps the cached card" || fail "10 the card was asked again: $OUT / $AFTER"
OUT=$(WHEEL_PANE=$(pane_in /c/sub) "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" link preview sub.txt 2>&1)
has "11 a pane's address is read from the pane's directory, not its project" "$OUT" "/c/sub"
sed -i '' 's/^version = .*/version = "2"/' "$T/plugins/links/wheel-plugin.toml"
sleep 2
OUT=$(w link preview https://example.test/x --space "$A" 2>&1)
case "$OUT" in *"call 1"*) fail "9 a plugin folder change keeps the old card: $OUT" ;; *) pass "9 a plugin folder change drops the cached cards" ;; esac

echo "$FAILS failed"
[ "$FAILS" -eq 0 ]
