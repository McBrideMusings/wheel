#!/bin/bash
# Check wheel-7bjs.3: the diff built-in expands the unchanged lines around each hunk from the
# snapshot `wheel artifact new` takes, and sends line comments back with wheel.set("review").
# A throwaway wheeld and the hidden GPUI app (never shown, never focused); each click is a real
# click() in the web pane's WKWebView through the app's /web/eval.
# Case 1: `artifact new` run in the checkout puts snapshot.json in the post, holding each changed
#         file as it is now.
# Case 2: src/a.rs draws a gap row before, between and after its two hunks (27, 13 and 7 lines).
# Case 3: Show 20 on the leading gap reveals the 20 lines above the first hunk (8-27), leaving 7.
# Case 4: Show all on the trailing gap reveals new lines 55-61 with the file's own text.
# Case 5: b.txt changed after the patch was made, before the post: it shows its hunk and no gap row.
# Case 6: a range comment (new 31-33, by + and shift-+), a one-line comment on a deleted line
#         (old 50) and a note come back from `wheel artifact state <pane> review` with their
#         snippets.
# Case 7: words typed in a comment box stay when Show all redraws the file.
# Case 8: a new file (hunk -0,0 +1,5) draws its five lines and no gap row.
#
#   tools/gpui-diff-review.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/diff-review}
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
mkdir -p "$T/support" "$T/logs" "$T/proj/src"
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

# The checkout: src/a.rs gains two lines after line 30 and loses line 50; b.txt changes line 5,
# then changes again before the post is made.
P="$T/proj"
git -C "$P" init -q
for n in $(seq 1 60); do echo "line $n"; done > "$P/src/a.rs"
for n in $(seq 1 10); do echo "b $n"; done > "$P/b.txt"
git -C "$P" add -A && git -C "$P" -c user.name=t -c user.email=t@t commit -qm base
python3 - "$P" <<'PY'
import sys
p = sys.argv[1]
a = open(p + "/src/a.rs").read().splitlines()
a = a[:30] + ["new A", "new B"] + a[30:49] + a[50:]
open(p + "/src/a.rs", "w").write("\n".join(a) + "\n")
b = open(p + "/b.txt").read().splitlines()
b[4] = "b five"
open(p + "/b.txt", "w").write("\n".join(b) + "\n")
PY
printf 'c 1\nc 2\nc 3\nc 4\nc 5\n' > "$P/c.txt"
git -C "$P" add -N c.txt
git -C "$P" diff > "$T/change.patch"
cp "$T/change.patch" "$P/change.patch"
sed -i '' 's/^b five$/b FIVE/' "$P/b.txt"

SPACE=$(w space new --dir "$P")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w artifact builtin install diff > "$T/builtin.txt" 2>&1
( cd "$P/src" && env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" \
  artifact new change --space "$SPACE" --renderer diff ../change.patch ) > "$T/post.txt" 2>&1
POST_DIR="$P/.wheel/artifacts/change"
w pane kind "$PANE" web --artifact change > /dev/null
echo "space $SPACE: pane $PANE, post $POST_DIR"

# Case 1
if python3 - "$POST_DIR/snapshot.json" "$P" <<'PY'
import json, sys
files = json.load(open(sys.argv[1]))["files"]
assert sorted(files) == ["b.txt", "c.txt", "src/a.rs"], sorted(files)
assert files["src/a.rs"] == open(sys.argv[2] + "/src/a.rs").read()
PY
then pass "1 snapshot.json holds src/a.rs, b.txt and c.txt, as they were at artifact new"
else fail "1 snapshot.json: $(ls "$POST_DIR") $(cat "$T/post.txt")"; fi

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

evaljs() {
  python3 -c 'import json,sys; print(json.dumps({"pane": sys.argv[1], "js": sys.argv[2]}))' "$1" "$2" > "$T/eval.json"
  curl -s -m 10 -H "$AUTH" -X POST --data-binary @"$T/eval.json" "http://127.0.0.1:$DEBUG/web/eval" 2>/dev/null
}
wait_eval() {
  for _ in $(seq 1 75); do
    out=$(evaljs "$1" "$2")
    case "$out" in *"$3"*) echo "$out"; return 0 ;; esac
    sleep 0.2
  done
  echo "$out"
  return 1
}
# Helpers in the page, in a block since every eval shares one global scope: sec(name) is a file's section, gaps(name) its gap rows' text, row(name,
# kind, n) the row of that kind whose number is n.
HELP='const sec=(f)=>[...document.querySelectorAll("section")].find(s=>s.querySelector("h2 span").textContent===f);
const gaps=(f)=>[...sec(f).querySelectorAll(".gap span")].map(s=>s.textContent);
const row=(f,k,n)=>[...sec(f).querySelectorAll(".row."+k)].find(r=>r.querySelector(".n").textContent===String(n));
const btn=(root,t)=>[...root.querySelectorAll("button")].find(b=>b.textContent===t);'
js() { evaljs "$PANE" "{ $HELP $1 }"; }

wait_eval "$PANE" 'document.readyState + " " + document.querySelectorAll("section").length' "complete 3" > "$T/ready.txt" \
  || fail "page never drew three files: $(cat "$T/ready.txt")"

# Case 2
G=$(js 'JSON.stringify(gaps("src/a.rs"))')
case "$G" in *'⋯ 27 unchanged lines'*'⋯ 13 unchanged lines'*'⋯ 7 unchanged lines'*) pass "2 gap rows: $G" ;; *) fail "2 gap rows: $G" ;; esac

# Case 3
js 'btn(sec("src/a.rs").querySelector(".gap"),"Show 20").click(); "ok"' > /dev/null
G=$(js 'const s=sec("src/a.rs"); const ns=[...s.querySelectorAll(".row.ctx")].map(r=>+r.querySelector(".n").textContent).filter(n=>n<28); JSON.stringify([gaps("src/a.rs")[0], ns[0], ns[ns.length-1], ns.length, row("src/a.rs","ctx",8).querySelector(".t").textContent])')
case "$G" in *'⋯ 7 unchanged lines'*',8,27,20,'*' line 8'*) pass "3 Show 20: $G" ;; *) fail "3 Show 20: $G" ;; esac

# Case 4
js 'const g=[...sec("src/a.rs").querySelectorAll(".gap")]; btn(g[g.length-1],"Show all").click(); "ok"' > /dev/null
G=$(js 'JSON.stringify([gaps("src/a.rs"), row("src/a.rs","ctx",55)?.querySelector(".t").textContent, row("src/a.rs","ctx",61)?.querySelector(".t").textContent, !!row("src/a.rs","ctx",62)])')
case "$G" in *'⋯ 13 unchanged lines'*'" line 54'*'" line 60'*',false]'*) pass "4 Show all on the tail: $G" ;; *) fail "4 Show all on the tail: $G" ;; esac

# Case 5
G=$(js 'JSON.stringify([gaps("b.txt").length, sec("b.txt").querySelectorAll(".row.add").length])')
case "$G" in '"[0,1]"'*|*'[0,1]'*) pass "5 stale b.txt: no gap row, its hunk drawn ($G)" ;; *) fail "5 stale b.txt: $G" ;; esac

# Case 6
js 'row("src/a.rs","add",31).querySelector(".g button").click(); row("src/a.rs","ctx",33).querySelector(".g button").dispatchEvent(new MouseEvent("click",{shiftKey:true,bubbles:true})); "ok"' > /dev/null
js 'const c=sec("src/a.rs").querySelector(".card textarea"); c.value="these three"; btn(c.parentElement,"Comment").click(); "ok"' > /dev/null
js 'row("src/a.rs","del",50).querySelector(".g button").click(); const c=sec("src/a.rs").querySelector(".card textarea"); c.value="why drop it"; btn(c.parentElement,"Comment").click(); document.getElementById("note").value="looks fine"; document.getElementById("send").click(); "ok"' > /dev/null
wait_eval "$PANE" 'document.getElementById("status").textContent + "|" + document.getElementById("count").textContent' "Sent|2 comments" > "$T/sent.txt" \
  || fail "6 page did not say Sent: $(cat "$T/sent.txt")"
w artifact state "$PANE" review > "$T/review.json" 2>&1
if python3 - "$T/review.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
r = r.get("review", r)
want = [
    {"patch": "change.patch", "path": "src/a.rs", "side": "new", "startLine": 31, "endLine": 33, "snippet": "new A\nnew B\nline 31", "body": "these three"},
    {"patch": "change.patch", "path": "src/a.rs", "side": "old", "startLine": 50, "endLine": 50, "snippet": "line 50", "body": "why drop it"},
]
assert r["comments"] == want, r["comments"]
assert r["note"] == "looks fine", r
PY
then pass "6 review: $(tr -d '\n' < "$T/review.json")"
else fail "6 review: $(cat "$T/review.json")"; fi

# Case 7
js 'row("src/a.rs","add",32).querySelector(".g button").click(); const c=sec("src/a.rs").querySelector(".card textarea"); c.value="half a thought"; c.dispatchEvent(new Event("input")); "ok"' > /dev/null
js 'btn(sec("src/a.rs").querySelectorAll(".gap")[0],"Show all").click(); "ok"' > /dev/null
G=$(js 'JSON.stringify([sec("src/a.rs").querySelector(".card textarea")?.value, sec("src/a.rs").querySelectorAll(".gap").length])')
case "$G" in *'half a thought'*) pass "7 draft kept through Show all: $G" ;; *) fail "7 draft lost: $G" ;; esac

# Case 8
G=$(js 'JSON.stringify([gaps("c.txt").length, sec("c.txt").querySelectorAll(".row.add").length, row("c.txt","add",5)?.querySelector(".t").textContent])')
case "$G" in *'[0,5,'*'+c 5'*) pass "8 new file: $G" ;; *) fail "8 new file: $G" ;; esac

curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/after.png" > /dev/null
echo "snapshot $T/after.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
