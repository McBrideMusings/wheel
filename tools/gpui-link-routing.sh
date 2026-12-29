#!/bin/bash
# Check wheel-0alc: `links.open` (wheel|os) decides where a link that leaves its view opens, and
# `links.modifier` held reverses it, in a chat, a web (artifact) pane and a browser pane; a file
# link in a reply is a chip whose hover card offers Reveal in Finder and Open.
# A throwaway wheeld with the fake agent and the hidden GPUI app (never shown, never focused).
# Page clicks are click() in the pane's WKWebView through /web/eval, which carries no modifier
# keys (WebKit reads them from the real event, which a hidden check never sends), so the reversal
# in a page is covered by `opens_in_os`'s unit test and the chat cases here; chat links are driven
# through the debug server's /link. A page opens a window only from the person's own click or key
# (`no_popups_unasked`), and /web/eval is neither, so a `window.open` is checked only to open
# nothing when no click asked for it (B3). A file: page reads only its own folder, however the pane
# got to it (F1-F12). The hidden app records a system open
# in /state `last_link` with `skipped: true` and opens nothing.
#
#   tools/gpui-link-routing.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
T=${PR_DIR:-/private/tmp/claude/wheel/link-routing}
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
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

# Listed before the agent's space, to hold a mirror of its pane (I1).
EARLY=$(w space new --dir "$T/proj" --name early)
SPACE=$(w space new --dir "$T/proj")
AGENT_PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
SITE=$(w artifact new site --space "$SPACE")
cat > "$SITE/index.html" <<'HTML'
<!doctype html><title>links</title>
<a id="out" href="https://example.com/out">out</a>
<a id="blank" target="_blank" href="https://example.com/blank">blank</a>
<a id="smb" href="smb://host/share">smb</a>
<a id="ssh" href="ssh://host">ssh</a>
<a id="mailto" href="mailto:a@b.c">mailto</a>
<a id="wfile" href="wheel://file/etc/hosts">wheel file</a>
<a id="file" href="file:///etc/hosts">file</a>
<button id="win" onclick="window.open('https://example.com/win', '_blank')">win</button>
HTML
cat > "$T/proj/page.html" <<'HTML'
<!doctype html><title>browser page</title>
<a id="plain" href="https://example.com/plain">plain</a>
<a id="blank" target="_blank" href="https://example.com/b2">blank</a>
HTML
# Served over http: a file: page's own file: links are navigation inside its folder.
cat > "$T/proj/served.html" <<'HTML'
<!doctype html><title>served page</title>
<a id="smb" href="smb://host/share">smb</a>
<a id="ssh" href="ssh://host">ssh</a>
<a id="mailto" href="mailto:a@b.c">mailto</a>
<a id="wfile" href="wheel://file/etc/hosts">wheel file</a>
<a id="wblank" target="_blank" href="wheel://file/etc/paths">wheel file, new window</a>
<a id="zip" href="/start">redirected download</a>
HTML
cat > "$T/serve.py" <<'PY'
import functools, http.server, sys
class H(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/start":
            self.send_response(302); self.send_header("Location", "/file.zip"); self.end_headers()
        else:
            super().do_GET()
    def log_message(self, *a): print(self.path, flush=True)
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), functools.partial(H, directory=sys.argv[2])).serve_forever()
PY
printf 'PK' > "$T/proj/file.zip"
WEB=$(free_port)
python3 -I "$T/serve.py" "$WEB" "$T/proj" > "$T/serve.out" 2>&1 &
PIDS+=($!)
echo "fn main() {}" > "$T/proj/fixture.rs"
SITE_PANE=$(w pane split "$AGENT_PANE" right)
w pane kind "$SITE_PANE" web --artifact site > /dev/null
BROWSER=$(w pane split "$SITE_PANE" down)
w pane kind "$BROWSER" browser --page "file://$T/proj/page.html" > /dev/null
w pane start "$AGENT_PANE" agent --agent claude > "$T/start.txt" 2>&1
echo "space $SPACE: agent $AGENT_PANE, site $SITE_PANE, browser $BROWSER"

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
# settled <python condition on l, the space's link settings>: wait until the app has the setting.
settled() {
  for _ in $(seq 1 50); do
    state | python3 -c 'import json,sys; s=json.load(sys.stdin); sys.exit(0 if any(eval(sys.argv[2]) for l in s.get("link_settings", []) if l["space"] == sys.argv[1]) else 1)' "$SPACE" "$1" && return 0
    sleep 0.2
  done
  echo "link settings never became $1: $(state | python3 -c 'import json,sys; print(json.load(sys.stdin).get("link_settings"))')"
  return 1
}
state() { curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG/state"; }
# last <field>: the field of /state's last_link, JSON.
last() { state | python3 -c 'import json,sys; s=json.load(sys.stdin); print(json.dumps((s.get("last_link") or {}).get(sys.argv[1])))' "$1"; }
# expect <case> <opened> [js pane] [js]: run the script, then wait for last_link to say <opened>.
expect() {
  local case=$1 want=$2 pane=$3 js=$4 before
  before=$(state | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("last_link")))')
  evaljs "$pane" "$js" > "$T/eval-out.txt"
  for _ in $(seq 1 50); do
    now=$(state | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("last_link")))')
    [ "$now" != "$before" ] && break
    sleep 0.2
  done
  [ "$now" = "$before" ] && { fail "$case: nothing happened (last link $now, eval $(cat "$T/eval-out.txt"))"; return; }
  case "$now" in *"\"opened\": \"$want\""*) pass "$case: $now" ;; *) fail "$case wanted opened $want: $now (eval $(cat "$T/eval-out.txt"))" ;; esac
}

wait_eval "$SITE_PANE" 'document.readyState' 'complete' > "$T/ready-site.txt" || fail "site page never loaded: $(cat "$T/ready-site.txt")"
wait_eval "$BROWSER" 'document.readyState + " " + document.title' 'complete browser page' > "$T/ready-browser.txt" || fail "browser page never loaded: $(cat "$T/ready-browser.txt")"

echo "== links.open = wheel (the default)"
expect "A1 web pane link outside its folder opens a browser pane beside it" pane "$SITE_PANE" 'document.getElementById("out").click(); "clicked"'
expect "A2 web pane target=_blank opens a browser pane beside it" pane "$SITE_PANE" 'document.getElementById("blank").click(); "clicked"'
wait_eval "$BROWSER" 'document.readyState + " " + document.title' 'complete browser page' > /dev/null
expect "A5 browser pane target=_blank loads in the pane itself" here "$BROWSER" 'document.getElementById("blank").click(); "clicked"'
BROWSERS=$(w pane ls | awk -v s="$SPACE" '$1 == s && $3 == "browser"' | wc -l | tr -d ' ')
[ "$BROWSERS" = 3 ] && pass "A1-A2 made two browser panes beside the site (3 in all)" || fail "browser panes after A1-A2: $BROWSERS, wanted 3"

w config set --machine links.open os > "$T/config.txt" 2>&1 || fail "config set links.open os: $(cat "$T/config.txt")"
settled 'l["open_os"]' || fail "the app never read links.open = os"
echo "== links.open = os, no restart"
expect "B1 web pane link outside its folder goes to the system" system "$SITE_PANE" 'document.getElementById("out").click(); "clicked"'
evaljs "$SITE_PANE" 'setTimeout(() => window.open("https://example.com/unasked", "_blank"), 2500); "armed"' > /dev/null
sleep 4
case "$(last url)" in *unasked*) fail "B3 a window.open nobody clicked for reached the system: $(last url)" ;; *) pass "B3 a window.open nobody clicked for opened nothing (last link $(last url))" ;; esac
w pane page "$BROWSER" "file://$T/proj/page.html" > /dev/null
wait_eval "$BROWSER" 'document.readyState + " " + document.title' 'complete browser page' > /dev/null
expect "B4 browser pane target=_blank goes to the system" system "$BROWSER" 'document.getElementById("blank").click(); "clicked"'

echo "== schemes a page may not hand to the system"
# click <case> <opened> <pane> <id>
click() { expect "$1" "$2" "$3" "document.getElementById(\"$4\").click(); \"clicked\""; }
wait_eval "$SITE_PANE" 'document.readyState' 'complete' > /dev/null
click "S1 artifact page smb:" refused "$SITE_PANE" smb
click "S2 artifact page ssh:" refused "$SITE_PANE" ssh
click "S3 artifact page mailto:" system "$SITE_PANE" mailto
click "S4 artifact page wheel://file" refused "$SITE_PANE" wfile
# WebKit itself refuses an artifact page's file: link, so the check is that nothing opens.
before=$(last url); evaljs "$SITE_PANE" 'document.getElementById("file").click(); "clicked"' > /dev/null; sleep 2
[ "$(last url)" = "$before" ] && pass "S5 artifact page file: opens nothing" || fail "S5 artifact page file: $(last url) $(last opened)"
served() {
  w pane page "$BROWSER" "http://127.0.0.1:$WEB/served.html" > /dev/null
  wait_eval "$BROWSER" 'document.readyState + " " + document.title' 'complete served page' > /dev/null || fail "served page never loaded"
}
served
click "S6 browser pane smb:" refused "$BROWSER" smb
click "S7 browser pane ssh:" refused "$BROWSER" ssh
click "S8 browser pane mailto:" system "$BROWSER" mailto
click "S9 browser pane wheel://file" refused "$BROWSER" wfile
click "S10 browser pane wheel://file in a new window" refused "$BROWSER" wblank

echo "== downloads (a hidden app hands none to the default browser)"
# fetched: how many times the download was asked for. refused: what the pane says of it.
fetched() { grep -c '^/file.zip$' "$T/serve.out"; }
refused() { state | python3 -c 'import json,sys; print((json.load(sys.stdin)["panes"][sys.argv[1]]["bridge"].get("failure") or {}).get("address") or "")' "$BROWSER"; }
# download <case> <handed|refused> <command...>: from the served page, run the command and see
# whether the pane hands the redirected download on or says it cannot show it.
download() {
  local case=$1 want=$2 n got; shift 2
  served; n=$(fetched)
  "$@" > /dev/null
  for _ in $(seq 1 50); do [ "$(fetched)" -gt "$n" ] && break; sleep 0.2; done
  [ "$(fetched)" -gt "$n" ] || { fail "$case: the download was never asked for"; return; }
  sleep 1
  got=handed; [ -n "$(refused)" ] && got=refused
  [ "$got" = "$want" ] && pass "$case" || fail "$case: $got, wanted $want"
}
download "D1 a clicked link redirected to a download is handed on" handed evaljs "$BROWSER" 'document.getElementById("zip").click(); "clicked"'
download "D2 an address the pane was sent to, redirected to a download, is handed on" handed w pane page "$BROWSER" "http://127.0.0.1:$WEB/start"
download "D3 a redirect the page started itself says it cannot be shown" refused evaljs "$BROWSER" 'location = "/start"; "gone"'

echo "== a file: page reads only its own folder"
# root/evil/index.html asks for root/outside.js, which is above its folder; root/top.html is beside it.
mkdir -p "$T/root/evil"
echo 'window.outside = 1' > "$T/root/outside.js"
printf '<!doctype html><title>top</title><script src="outside.js"></script><a id="go" href="evil/index.html">go</a>' > "$T/root/top.html"
printf '<!doctype html><title>evil</title><script src="../outside.js"></script>' > "$T/root/evil/index.html"
# open <file under root>; go <script>: the pane is sent there, or the page's own script moves it.
open() { w pane page "$BROWSER" "file://$T/root/$1" > /dev/null; }
go() { evaljs "$BROWSER" "$1; \"gone\"" > /dev/null; }
# shows <case> <title> <loaded|blocked>: wait for that page, then see whether it read outside.js.
shows() {
  if ! out=$(wait_eval "$BROWSER" 'document.readyState + " " + document.title + " " + (window.outside === 1 ? "loaded" : "blocked")' "complete $2 "); then
    fail "$1: page $2 never showed: $out"; return
  fi
  case "$out" in *"complete $2 $3"*) pass "$1: $2 $3" ;; *) fail "$1: wanted $2 $3, got $out" ;; esac
}
open evil/index.html; shows "F1 the parent of the folder is blocked" evil blocked
open top.html; shows "F2 a page's own folder loads" top loaded
open evil/index.html; shows "F3 blocked after the wider page" evil blocked
go 'history.back()'; shows "F4 Back to the wider page shows it" top loaded
open evil/index.html; shows "F5 wide, narrow, Back, narrow" evil blocked
go 'history.back()'; shows "F6 Back again" top loaded
go 'history.forward()'; shows "F7 wide, narrow, Back, Forward" evil blocked
go 'history.back()'; shows "F8 Back keeps its place in the history" top loaded
go 'document.getElementById("go").click()'; shows "F9 the wider page's own link to the narrow one" evil blocked
go 'history.back()'; shows "F10 Back from the link" top loaded
go 'history.forward()'; shows "F11 Forward to the linked page" evil blocked

grep -q "web content process ended" "$T/app.out" && fail "F12 a process ended for its folder was taken as a lost page: $(grep -m1 'web content process ended' "$T/app.out")" || pass "F12 a process ended for its folder reloads nothing"

echo "== chat"
AGENT=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["agent"])' "$T/start.txt")
echo "agent pane $AGENT_PANE runs $AGENT"
w agent send "$AGENT_PANE" "See https://example.com/chat and $T/proj/fixture.rs here." --timeout 30 > "$T/send.out" 2>&1 || fail "agent send: $(cat "$T/send.out")"
link() { curl -s -m 10 -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/link?agent=$AGENT&label=$1&do=$2&keys=${3:-}"; }
for _ in $(seq 1 50); do
  out=$(link fixture.rs hover)
  case "$out" in *"404"*|*"no drawn link"*) sleep 0.3 ;; *) break ;; esac
done
HOVER=$(state | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("link_hover")))')
case "$HOVER" in *'"card": ['*"\"text\": \"$T/proj/fixture.rs\""*) pass "C1 hovering the file chip shows its card with the full path: $HOVER" ;; *) fail "C1 file hover: $HOVER (route said $out)" ;; esac
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/chat-file-card.png" > /dev/null
state | python3 -c 'import json,sys; s=json.load(sys.stdin); print("after the snapshot: hover", json.dumps(s.get("link_hover")), "cards", s.get("link_cards"))'
link fixture.rs reveal > /dev/null; sleep 0.3
[ "$(last opened)" = '"reveal"' ] && pass "C2 Reveal in Finder reveals $(last url)" || fail "C2 reveal: $(state | python3 -c 'import json,sys; print(json.load(sys.stdin).get("last_link"))')"
link fixture.rs open > /dev/null; sleep 0.3
[ "$(last opened)" = '"system"' ] && [ "$(last url)" = "\"file://$T/proj/fixture.rs\"" ] && pass "C3 Open opens $(last url) with its app" || fail "C3 open: $(last opened) $(last url)"
link "https://example.com/chat" hover > /dev/null; sleep 0.3
HOVER=$(state | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("link_hover")))')
case "$HOVER" in *'"text": "https://example.com/chat"'*) pass "C4 hovering a page link shows its address: $HOVER" ;; *) fail "C4 page hover: $HOVER" ;; esac
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/chat-web-card.png" > /dev/null
link "https://example.com/chat" click > /dev/null; sleep 0.3
[ "$(last opened)" = '"system"' ] && pass "C5 with links.open = os a plain click on a page goes to the system" || fail "C5: $(last opened)"
link "https://example.com/chat" click command > /dev/null; sleep 0.3
[ "$(last opened)" = '"pane"' ] && pass "C6 with links.open = os a Command-click opens a browser pane beside the chat" || fail "C6: $(last opened)"
w config set --machine links.open wheel > /dev/null 2>&1; settled 'not l["open_os"]' || fail "the app never read links.open = wheel"
link "https://example.com/chat" click > /dev/null; sleep 0.3
[ "$(last opened)" = '"pane"' ] && pass "C7 with links.open = wheel a plain click opens a browser pane" || fail "C7: $(last opened)"
link "https://example.com/chat" click command > /dev/null; sleep 0.3
[ "$(last opened)" = '"system"' ] && pass "C8 with links.open = wheel a Command-click goes to the system" || fail "C8: $(last opened)"
w config set --machine links.modifier shift > /dev/null 2>&1; settled 'l["modifier"] == "Shift"' || fail "the app never read links.modifier = shift"
link "https://example.com/chat" click shift > /dev/null; sleep 0.3
[ "$(last opened)" = '"system"' ] && pass "C9 links.modifier = shift: a Shift-click goes to the system" || fail "C9: $(last opened)"

echo "== ids"
OTHER=$(w space new --dir "$T/proj" --name other)
# The mirror carries the agent too and comes first in the layout: the id still opens the source.
MIRROR=$(w pane mirror "$AGENT_PANE" --space "$EARLY") || fail "pane mirror"
sleep 1
w agent send "$AGENT_PANE" "Ids: space $OTHER and agent $AGENT." --timeout 30 > "$T/send-ids.out" 2>&1 || fail "agent send: $(cat "$T/send-ids.out")"
quoted() { python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"; }
# The chip is the id and the pane's name as the reply draws it: "w8 · Claude".
drawn_chip() { state | python3 -c 'import json,re,sys
for t in json.load(sys.stdin).get("chat_texts") or []:
    m = re.search(r"and agent (" + sys.argv[1] + r" · .*)\.$", t["text"])
    if m: print(m.group(1)); break' "$AGENT"; }
for _ in $(seq 1 50); do
  CHIP=$(drawn_chip)
  [ -n "$CHIP" ] && break
  curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/chat-ids.png" > /dev/null
  sleep 0.3
done
curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/chat-ids.png" > /dev/null
CHIP=$(quoted "$CHIP")
for _ in $(seq 1 50); do
  out=$(link "$CHIP" click)
  case "$out" in *"404"*|*"no drawn link"*) sleep 0.3 ;; *) break ;; esac
done
sleep 0.3
[ "$(last opened)" = '"focus"' ] && [ "$(last pane)" = "\"$AGENT_PANE\"" ] && [ "$(last missing)" = null ] \
  && pass "I1 an agent id opens its pane $AGENT_PANE, not the mirror $MIRROR" || fail "I1 agent id: $(last opened) $(last pane) (route said $out)"
out=$(link "$(quoted "$OTHER · other")" click); sleep 1
ACTIVE=$(state | python3 -c 'import json,sys; print(json.load(sys.stdin)["active"])')
[ "$(last opened)" = '"space"' ] && [ "$ACTIVE" = "$OTHER" ] \
  && pass "I2 a space id shows its space $OTHER" || fail "I2 space id: $(last opened), showing $ACTIVE (route said $out)"

grep -c "page link from\|link from\|link card from" "$T/app.out" | sed 's/^/link log lines in app.out: /'
echo "snapshots $T/chat-file-card.png $T/chat-web-card.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit "$FAILS"
