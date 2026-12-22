#!/usr/bin/env bash
# wheel-vta02.4 (ADR-0068 § Opening a file in another app): a file on another machine's wheeld
# opens through the one open-file route. Two throwaway wheelds: A, the hidden app's own, and B, a
# "remote" host whose one address is ssh://127.0.0.1 (this Mac's sshd and the person's keys; the
# far end's `wheel` is pointed at B), shown in a window of its own. On B a Files pane and a fake
# agent whose reply names B's files. Then:
#   - the Files pane card's Open copies B's file to ~/Library/Caches/Wheel/remote/<B>/<path>, and
#     a write to that copy (what an app's save does) reaches B; once B's file moves on, a write to
#     the copy is refused (412) and B keeps its own, and Download then says the Mac's copy holds
#     edits B has not taken; the refusal's notice offers Keep Mine, which writes the copy over B's
#     file (B's home file for a ~/ copy; for a file B deleted, each says it is gone and keeps the edits), and Take
#     Theirs, which replaces the copy with B's version so Download takes it again;
#   - the chat link's menu has no Show in Finder for B's file; Open in ▸ Default app copies it and
#     a save to the copy reaches B; Show in Finder is not offered, and a reveal of B's file shows its copy;
#   - Open on B's video signs a link, and the link streams the file by range with no token;
#   - a script is never copied to be opened, since opening runs it;
#   - a link to a file B has since deleted raises a notice that it did not open;
#   - a link naming ~/ opens B's home's file (B's wheeld runs with a HOME of its own), and a save to
#     its copy reaches B;
#   - relaunched under a scratch HOME and paired with B over its pinned (self-signed) https route,
#     Open on B's video copies it rather than signing a link, since macOS's players do not trust
#     the pin.
# The hidden app launches no app: it records what it would have opened. Exits 0 with SKIP when ssh
# to 127.0.0.1 needs a prompt. Prints PASS or FAIL per check; kills what it starts by pid.
#
#   .claude/skills/project-verify/tools/files-open-remote.sh [path to Wheel.app]
#   # default clients/gpui/target/app/Wheel.app; run after `python3 clients/gpui/tools/build.py release`
#   # and `cargo build -p wheeld -p wheel-cli`
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
set -u
ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
T=${OPEN_DIR:-/private/tmp/claude/wheel/files-open-remote}
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
cleanup() {
  [ -n "${B_ID:-}" ] && rm -rf "$HOME/Library/Caches/Wheel/remote/$B_ID"
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  sleep 0.5
  for p in "${PIDS[@]}"; do kill -9 "$p" 2>/dev/null; done
}
trap cleanup EXIT

# start <dir> <local port> [remote port]: a wheeld; with a remote port it listens there too.
start() {
  mkdir -p "$1/support" "$1/logs"
  if [ -n "${3:-}" ]; then printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$3" > "$1/machine.toml"; else : > "$1/machine.toml"; fi
  printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" >> "$1/machine.toml"
  "$WHEELD" --usage-fixture "$NO_USAGE" --listen "127.0.0.1:$2" --support-dir "$1/support" --machine-file "$1/machine.toml" \
    --log-dir "$1/logs" --cli "$WHEEL" >> "$1/wheeld.out" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 1 100); do
    [ -f "$1/support/token" ] && nc -z 127.0.0.1 "$2" > /dev/null 2>&1 && { [ -z "${3:-}" ] || nc -z 127.0.0.1 "$3" > /dev/null 2>&1; } && return
    sleep 0.2
  done
  echo "wheeld in $1 never listened"
}
on() { local d=$1 p=$2; shift 2; env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$p/ws" --token-file "$d/support/token" "$@"; }
# debug <method> <path> [body]: one debug-server request to the hidden app.
debug() { curl -s -X "$1" -H "Authorization: Bearer $(cat "$T/a/support/token")" ${3:+--data-binary "$3"} "http://127.0.0.1:$DEBUG$2"; }
field() { python3 -c "import json,sys; d=json.load(sys.stdin); print(eval(sys.argv[1]))" "$1"; }
enc() { python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"; }
# until_true <seconds> <python expression over W2's state>: waits for it; prints the last value.
until_true() {
  local v=""
  for _ in $(seq 1 $(($1 * 5))); do
    v=$(debug GET "/state?window=$W2" | field "$2" 2>/dev/null)
    [ "$v" = True ] && break
    sleep 0.2
  done
  echo "$v"
}
# until_file <seconds> <path> <text>: waits for the file to hold exactly the text.
until_file() {
  for _ in $(seq 1 $(($1 * 5))); do [ "$(tr -d '\0' < "$2" 2>/dev/null)" = "$3" ] && return 0; sleep 0.2; done
  return 1
}

[ -x "$APP/Contents/MacOS/Wheel" ] || { echo "FAIL no app at $APP: run python3 clients/gpui/tools/build.py release"; exit 1; }
if ! ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true > /dev/null 2>&1; then
  echo "SKIP: ssh to 127.0.0.1 needs a prompt"
  exit 0
fi
rm -rf "$T"
mkdir -p "$T/proj"
P="$T/proj"
printf 'hello from B\n' > "$P/notes.txt"
printf 'ab\0cd' > "$P/blob"
printf '0123456789abcdef' > "$P/clip.mp4"
printf 'here for now\n' > "$P/gone.txt"
printf '#!/bin/sh\necho ran\n' > "$P/run.command"
chmod +x "$P/run.command"
AL=$(port); BL=$(port); BR=$(port); DEBUG=$(port)
start "$T/a" "$AL"
mkdir -p "$T/bhome"
printf 'in B home\n' > "$T/bhome/home-notes.txt"
HOME="$T/bhome" start "$T/b" "$BL" "$BR"
B_ID=$(on "$T/b" "$BL" status --json | field "d['host']['id']")
SA=$(on "$T/a" "$AL" space new --dir "$T" --name on-a)
SB=$(on "$T/b" "$BL" space new --dir "$P" --name on-b)
PF=$(on "$T/b" "$BL" pane ls | awk -v s="$SB" '$1 == s {print $2; exit}')
on "$T/b" "$BL" pane kind "$PF" files --dir "$P" > /dev/null
PG=$(on "$T/b" "$BL" pane split "$PF" right)
on "$T/b" "$BL" pane start "$PG" agent --agent claude > "$T/start.txt" 2>&1
AG=$(on "$T/b" "$BL" status --json | python3 -c '
import json, sys
def find(v):
    if isinstance(v, dict):
        if v.get("id") == sys.argv[1] and v.get("agent"): return v["agent"]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            if (r := find(x)): return r
print(find(json.load(sys.stdin)))' "$PG")

printf '[{"id": "%s", "label": "viassh", "addresses": [{"route": "ssh", "url": "ssh://127.0.0.1"}], "enabled": true}]' "$B_ID" > "$T/servers.json"
# launch <log>: the hidden app, its pid in APP_PID, waited on until its debug server answers.
launch() {
  WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$T/b/support/token'" \
    WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" \
    WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows.json" \
    "$APP/Contents/MacOS/Wheel" --space "$SA" > "$1" 2>&1 &
  APP_PID=$!
  PIDS+=($APP_PID)
  for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done
}
launch "$T/app.out"
W2=$(debug POST "/servers/window?server=$B_ID" | field "d.get('window')")
[ "$(until_true 20 "d['connection'] == 'connected' and d['active'] == '$SB' and d['window_server'] == '$B_ID'")" = True ] && pass "window $W2 shows B's space through the ssh tunnel" || fail "window $W2 never showed B's space: $(tail -3 "$T/app.out")"

CACHE="$HOME/Library/Caches/Wheel/remote/$B_ID"
REAL=$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$P")
F="d['panes']['$PF']['files']"
# click <frame id>: a click at the middle of the control the Files pane drew last frame.
click() {
  local f; f=$(debug GET "/state?window=$W2" | field "' '.join(str(x) for x in $F['frames'].get('$1', []))")
  [ -n "$f" ] || { fail "no frame for $1"; return; }
  read -r x y fw fh <<<"$f"
  debug POST "/pane/click?window=$W2&x=$(echo "$x + $fw / 2" | bc -l)&y=$(echo "$y + $fh / 2" | bc -l)" > /dev/null
}

# The Files pane's card: Open copies B's file here and a save to the copy goes back.
[ "$(until_true 20 "'files-row:blob' in $F['frames']")" = True ] || fail "the blob row is never drawn"
click files-row:blob
[ "$(until_true 15 "$F['open'] and $F['open']['shows'] == 'card' and 'files-card-open' in $F['frames']")" = True ] && pass "blob shows the info card" || fail "blob's card: $(debug GET "/state?window=$W2" | field "$F['open']")"
click files-card-open
COPY="$CACHE$REAL/blob"
[ "$(until_true 15 "any(c['local'] == '$COPY' and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && cmp -s "$COPY" "$P/blob" && pass "Open copies B's blob to $COPY" || fail "the card's Open: $(debug GET "/state?window=$W2" | field "d['opened_files']")"
printf 'saved on the Mac' > "$COPY"
until_file 10 "$P/blob" 'saved on the Mac' && pass "a save to the copy reaches B" || fail "B's blob after the save: $(cat "$P/blob")"
[ "$(until_true 10 "any(s['local'] == '$COPY' and s['saved'] for s in d['opened_files']['saves'])")" = True ] && pass "the app records the save as sent" || fail "saves: $(debug GET "/state?window=$W2" | field "d['opened_files']['saves']")"
sleep 0.5
# Still binary, so the pane keeps the card and its Open.
printf 'changed on B\0' > "$P/blob"
printf 'a stale save' > "$COPY"
[ "$(until_true 10 "any(s['local'] == '$COPY' and s.get('status') == 412 for s in d['opened_files']['saves'])")" = True ] && [ "$(tr -d '\0' < "$P/blob")" = 'changed on B' ] && pass "a save over a file B changed since is refused, and B keeps its own" || fail "after B moved on: B holds '$(tr -d '\0' < "$P/blob")', saves $(debug GET "/state?window=$W2" | field "d['opened_files']['saves']")"
[ "$(until_true 5 "any(t['id'] == 'save-back:$COPY' for t in d['toasts'])")" = True ] && pass "the refused save is told in a notice" || fail "no notice for the refused save: $(debug GET "/state?window=$W2" | field "[t['id'] for t in d['toasts']]")"
[ "$(until_true 10 "$F['open'] and $F['open']['shows'] == 'card' and 'files-card-open' in $F['frames']")" = True ] || fail "the card is gone after B's change"
click files-card-open
[ "$(until_true 10 "any('files $PF: open: ' in l for l in d['log'][-5:])")" = True ] || fail "Open again was not pressed"
sleep 1
[ "$(tr -d '\0' < "$COPY")" = 'a stale save' ] && pass "Open again keeps the refused save on this Mac" || fail "Open again replaced the copy with: $(tr -d '\0' < "$COPY")"
[ "$(until_true 10 "'files-card-download' in $F['frames']")" = True ] || fail "the card has no Download"
click files-card-download
[ "$(until_true 10 "$F['open'] and 'holds edits its host has not taken' in ($F['open']['note'] or '')")" = True ] && pass "Download says the Mac's copy holds edits B has not taken" || fail "the card's note after Download: $(debug GET "/state?window=$W2" | field "$F['open']['note']")"

# The refused save's notice offers both ways out: Keep Mine writes the copy over B's file.
NOTICE="save-back:$COPY"
[ "$(until_true 5 "any(t['id'] == '$NOTICE' and t['actions'] == ['Keep Mine', 'Take Theirs'] for t in d['toasts'])")" = True ] && pass "the refused save's notice offers Keep Mine and Take Theirs" || fail "the notice's buttons: $(debug GET "/state?window=$W2" | field "[t for t in d['toasts'] if t['id'] == '$NOTICE']")"
debug POST "/toast/act?window=$W2&id=$(enc "$NOTICE")&action=keep-mine" > /dev/null
until_file 10 "$P/blob" 'a stale save' && [ "$(until_true 10 "any(c['local'] == '$COPY' and not c['refused'] and not c['busy'] for c in d['opened_files']['copies']) and not any(t['id'] == '$NOTICE' for t in d['toasts'])")" = True ] && pass "Keep Mine writes the Mac's copy over B's file and clears the refusal" || fail "after Keep Mine: B holds '$(tr -d '\0' < "$P/blob")', copies $(debug GET "/state?window=$W2" | field "d['opened_files']['copies']")"
sleep 0.5
# Take Theirs replaces the Mac's copy with B's version, and the card's Download takes it again.
printf 'B again\0' > "$P/blob"
printf 'another stale save' > "$COPY"
[ "$(until_true 10 "any(t['id'] == '$NOTICE' for t in d['toasts'])")" = True ] || fail "the second refused save raised no notice: $(debug GET "/state?window=$W2" | field "d['opened_files']['saves'][-2:]")"
debug POST "/toast/act?window=$W2&id=$(enc "$NOTICE")&action=take-theirs" > /dev/null
[ "$(until_true 10 "any(c['local'] == '$COPY' and not c['refused'] and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && cmp -s "$COPY" "$P/blob" && [ "$(tr -d '\0' < "$P/blob")" = 'B again' ] && pass "Take Theirs replaces the Mac's copy with B's version, and B keeps its own" || fail "after Take Theirs: the copy holds '$(tr -d '\0' < "$COPY")', B '$(tr -d '\0' < "$P/blob")', copies $(debug GET "/state?window=$W2" | field "d['opened_files']['copies']")"
[ "$(until_true 10 "'files-card-download' in $F['frames'] and not ($F['open']['note'] or '')")" = True ] || fail "the card still says: $(debug GET "/state?window=$W2" | field "$F['open']['note']")"
click files-card-download
[ "$(until_true 10 "bool($F['open'] and ($F['open'].get('downloaded') or {}).get('path'))")" = True ] && pass "Download takes the copy once it holds B's version" || fail "Download after Take Theirs: $(debug GET "/state?window=$W2" | field "($F['open'].get('downloaded'), $F['open']['note'])")"
GOT=$(debug GET "/state?window=$W2" | field "($F['open'].get('downloaded') or {}).get('path') or ''")
case "$GOT" in "$HOME"/Downloads/blob*) rm -f "$GOT" ;; esac
sleep 0.5
# Keep Mine on a pane showing the file in Quick Look (wheel-vta02.18): the pane keeps its note while the Mac's
# copy waits to go back, then shows B's file with no note once the save lands.
printf '%%PDF-1.4\n\0scene' > "$P/scene.pdf"
QCOPY="$CACHE$REAL/scene.pdf"
[ "$(until_true 20 "'files-row:scene.pdf' in $F['frames']")" = True ] || fail "the scene.pdf row is never drawn"
click files-row:scene.pdf
[ "$(until_true 15 "$F['open'] and $F['open']['shows'] == 'quicklook' and any(c['local'] == '$QCOPY' and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && pass "scene.pdf shows in Quick Look from a copy on this Mac" || fail "scene.pdf: $(debug GET "/state?window=$W2" | field "$F['open']")"
printf 'B moved on\0' > "$P/scene.pdf"
printf 'stale quick look save\0' > "$QCOPY"
QN="save-back:$QCOPY"
[ "$(until_true 10 "any(t['id'] == '$QN' for t in d['toasts']) and 'holds edits its host has not taken' in ($F['open']['note'] or '')")" = True ] && pass "the Quick Look pane says the copy holds edits B has not taken" || fail "quick look after the refusal: $(debug GET "/state?window=$W2" | field "$F['open']")"
debug POST "/toast/act?window=$W2&id=$(enc "$QN")&action=keep-mine" > /dev/null
until_file 10 "$P/scene.pdf" 'stale quick look save' && pass "Keep Mine writes the Quick Look copy over B's file" || fail "B's scene.pdf: $(tr -d '\0' < "$P/scene.pdf")"
[ "$(until_true 10 "$F['open'] and not ($F['open']['note'] or '') and bool($F['open']['local'])")" = True ] && sleep 2 && [ "$(until_true 3 "not ($F['open']['note'] or '')")" = True ] && pass "the Quick Look pane shows B's file with no note after Keep Mine" || fail "quick look after Keep Mine: $(debug GET "/state?window=$W2" | field "$F['open']")"
# A refused save whose file B then deletes: neither answer loses the Mac's edits. Each says the
# file is gone, and the notice comes back with the copy still refused.
printf 'B moved on again\0' > "$P/blob"
printf 'saved after B deleted it' > "$COPY"
[ "$(until_true 10 "any(t['id'] == '$NOTICE' for t in d['toasts'])")" = True ] || fail "the third refused save raised no notice: $(debug GET "/state?window=$W2" | field "d['opened_files']['saves'][-2:]")"
rm -f "$P/blob"
for answer in mine theirs; do
  debug POST "/toast/act?window=$W2&id=$(enc "$NOTICE")&action=$([ $answer = mine ] && echo keep-mine || echo take-theirs)" > /dev/null
  [ "$(until_true 10 "any('refused copy' in l and '\"took\":\"$answer\"' in l and '\"error\"' in l for l in d['log']) and any(t['id'] == '$NOTICE' for t in d['toasts']) and any(c['local'] == '$COPY' and c['refused'] and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && [ "$(cat "$COPY")" = 'saved after B deleted it' ] && pass "$answer on a file B deleted fails, says so, and keeps the Mac's edits refused" || fail "$answer on a deleted file: copy '$(cat "$COPY")', toasts $(debug GET "/state?window=$W2" | field "[t['text'] for t in d['toasts']]"), copies $(debug GET "/state?window=$W2" | field "[c for c in d['opened_files']['copies'] if c['local'] == '$COPY']")"
done

# The chat's file links.
on "$T/b" "$BL" agent send "$AG" "$REAL/notes.txt $REAL/clip.mp4 $REAL/run.command $REAL/gone.txt ~/home-notes.txt" > "$T/send.txt" 2>&1
# link <path> <do> [item]: the debug route on the link to <path>, which the chat shows as its name.
link() { debug POST "/link?window=$W2&agent=$AG&label=$(enc "$(basename "$1")")&do=$2${3:+&item=$3}"; }
for _ in $(seq 1 50); do link "$REAL/notes.txt" menu > "$T/link.out" 2>&1; grep -q '"link_menu"' "$T/link.out" && break; sleep 0.2; done
MENU=$(debug GET "/state?window=$W2" | field "d['link_menu']['open']")
[ "$(echo "$MENU" | python3 -c 'import ast,sys; m=ast.literal_eval(sys.stdin.read()); print(m and m["items"] == ["Attach as context", "Copy ▸", "-", "Open in ▸"] and m["remote"])')" = True ] && pass "B's file link's menu has no Show in Finder" || fail "the link menu: $MENU"
link "$REAL/notes.txt" menu open-default > /dev/null
NOTES="$CACHE$REAL/notes.txt"
[ "$(until_true 15 "any(c['local'] == '$NOTES' and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && [ "$(cat "$NOTES")" = 'hello from B' ] && pass "Open in ▸ Default app copies notes.txt from B" || fail "Default app on B's notes: $(debug GET "/state?window=$W2" | field "d['opened_files']")"
grep -q "open file: .*\"file\":\"$NOTES\".*\"skipped\":true" <(debug GET "/state?window=$W2" | field "'\n'.join(d['log'])") && pass "the copy is what the app would open" || fail "no open of the copy in the log"
printf 'edited in TextEdit\n' > "$NOTES"
until_file 10 "$P/notes.txt" 'edited in TextEdit' && pass "a save to the chat link's copy reaches B" || fail "B's notes.txt: $(cat "$P/notes.txt")"
# A save made while Wheel is not running goes back once a window reaches B again, through the new
# connection (the ssh tunnel comes up on another port).
kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
sleep 0.5
printf 'saved while Wheel was closed\n' > "$NOTES"
rm -f "$T/windows.json"
launch "$T/app-again.out"
W2=$(debug POST "/servers/window?server=$B_ID" | field "d.get('window')")
until_file 20 "$P/notes.txt" 'saved while Wheel was closed' && pass "a save made while Wheel was closed reaches B when it connects again" || fail "B's notes.txt after the relaunch: $(cat "$P/notes.txt")"
[ "$(until_true 20 "d['connection'] == 'connected'")" = True ] || fail "window $W2 never connected again"
REVEAL=$(link "$REAL/notes.txt" menu reveal)
case "$REVEAL" in *"no such item"*) pass "the menu runs no Show in Finder for B's file";; *) fail "reveal through the menu: $REVEAL";; esac
link "$REAL/notes.txt" reveal > /dev/null
[ "$(until_true 15 "any(l.find('open file: ') >= 0 and l.find('notes.txt') >= 0 and l.find('reveal') >= 0 for l in d['log'])")" = True ] && pass "a card Reveal of B's file copies it and shows the copy" || fail "card reveal: $(debug GET "/state?window=$W2" | field "d['last_link']")"
link "$REAL/notes.txt" hover > /dev/null
[ "$(until_true 5 "d['link_hover'] and d['link_hover']['buttons'] == ['link-card-open']")" = True ] && pass "the link card offers Open and no Reveal in Finder" || fail "the link card's buttons"

# A video streams from a signed link.
link "$REAL/clip.mp4" menu open-default > /dev/null
[ "$(until_true 15 "bool(d['opened_files']['last_stream'])")" = True ] && pass "Open on B's video signs a link" || fail "no stream link: $(debug GET "/state?window=$W2" | field "d['opened_files']")"
STREAM=$(debug GET "/state?window=$W2" | field "d['opened_files']['last_stream']")
case "$STREAM" in "http://127.0.0.1:"*/file/link/*/clip.mp4) pass "the link is on the tunnel's address: ${STREAM%%/file/link/*}/file/link/…";; *) fail "the link: $STREAM";; esac
[ "$(curl -s -r 3-6 "$STREAM")" = "3456" ] && pass "the link streams B's video by range with no token" || fail "the link served: $(curl -s -i -r 3-6 "$STREAM" | head -3)"
[ ! -e "$CACHE$REAL/clip.mp4" ] && pass "the video is not copied" || fail "the video was copied"

# A script is not fetched to be run.
link "$REAL/run.command" menu open-default > /dev/null
[ "$(debug GET "/state?window=$W2" | field "d['link_menu']['last'].get('refused')")" = "opening it would run it" ] && [ ! -e "$CACHE$REAL/run.command" ] && pass "a Terminal script on B is never copied to be opened" || fail "run.command: $(debug GET "/state?window=$W2" | field "d['link_menu']['last']")"

# A file B deleted after the reply named it: the copy fails and a notice says it did not open.
link "$REAL/gone.txt" menu > /dev/null
rm "$P/gone.txt"
link "$REAL/gone.txt" menu open-default > /dev/null
[ "$(until_true 15 "any(t['id'] == 'open-file:$REAL/gone.txt' for t in d['toasts'])")" = True ] && pass "a link to a file B has since deleted raises a notice that it did not open" || fail "no notice for gone.txt: $(debug GET "/state?window=$W2" | field "[t['id'] for t in d['toasts']]")"

# ~/ is B's home, not this Mac's.
link "~/home-notes.txt" menu open-default > /dev/null
[ "$(until_true 15 "any(c['local'].endswith('/home-notes.txt') and c['local'].startswith('$CACHE/') and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && pass "a ~/ link copies the file from B's home" || fail "~/home-notes.txt: $(debug GET "/state?window=$W2" | field "d['opened_files']")"
HOMECOPY=$(debug GET "/state?window=$W2" | field "next(c['local'] for c in d['opened_files']['copies'] if c['local'].endswith('/home-notes.txt'))")
[ "$(cat "$HOMECOPY" 2>/dev/null)" = 'in B home' ] && pass "the copy holds B's home file" || fail "the ~/ copy at $HOMECOPY holds: $(cat "$HOMECOPY" 2>&1)"
printf 'saved to B home\n' > "$HOMECOPY"
until_file 10 "$T/bhome/home-notes.txt" 'saved to B home' && pass "a save to the ~/ copy reaches B's home" || fail "B's home-notes.txt: $(cat "$T/bhome/home-notes.txt")"
sleep 0.5
# A refused save of a ~/ copy is answered on B's home file, not on a path named ~.
printf 'B home moved on\n' > "$T/bhome/home-notes.txt"
printf 'stale home save' > "$HOMECOPY"
HN="save-back:$HOMECOPY"
[ "$(until_true 10 "any(t['id'] == '$HN' for t in d['toasts'])")" = True ] || fail "the refused ~/ save raised no notice: $(debug GET "/state?window=$W2" | field "d['opened_files']['saves'][-2:]")"
debug POST "/toast/act?window=$W2&id=$(enc "$HN")&action=keep-mine" > /dev/null
until_file 10 "$T/bhome/home-notes.txt" 'stale home save' && pass "Keep Mine on a refused ~/ copy writes B's home file" || fail "after Keep Mine on the ~/ copy: B's home has '$(cat "$T/bhome/home-notes.txt")', log $(debug GET "/state?window=$W2" | field "[l for l in d['log'] if 'refused copy' in l][-2:]")"
debug GET "/state?window=$W2" > "$T/state-ssh.json"

# A pinned https route: macOS's players do not trust the pin, so B's video is copied, not streamed.
# Under a scratch HOME the app keeps B's credential in a file, never the Keychain.
kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
# A build that predates the credential file would ask the Keychain under the scratch HOME, which
# puts "Keychain Not Found" on the person's screen (mac-lib.sh refuses it the same way).
grep -qa wheel-gpui-server-credentials.json "$APP/Contents/MacOS/Wheel" || { fail "refusing the pinned-route launch: $APP predates the scratch-HOME credential file; rebuild it"; exit "$FAILS"; }
mkdir -p "$T/mhome"
echo '[]' > "$T/servers-https.json"
WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" HOME="$T/mhome" \
  WHEEL_GPUI_SERVERS_FILE="$T/servers-https.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows-https.json" \
  "$APP/Contents/MacOS/Wheel" --space "$SA" > "$T/app-https.out" 2>&1 &
APP_PID=$!
PIDS+=($APP_PID)
for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done
PAIRED=$(debug POST "/servers/pair?name=pinned" "$(on "$T/b" "$BL" remote pair --address 127.0.0.1)")
[ "$(field "[a['route'] for s in d if s['id'] == '$B_ID' for a in s['addresses']]" < "$T/servers-https.json")" = "['https']" ] && [ "$(field "all(a.get('fingerprint') for s in d if s['id'] == '$B_ID' for a in s['addresses'])" < "$T/servers-https.json")" = True ] && pass "the app pairs with B over its pinned https route" || fail "https pairing: $PAIRED $(cat "$T/servers-https.json")"
W2=$(debug POST "/servers/window?server=$B_ID" | field "d.get('window')")
[ "$(until_true 20 "d['connection'] == 'connected' and d['window_server'] == '$B_ID'")" = True ] || fail "window $W2 never reached B over https: $(tail -3 "$T/app-https.out")"
PINCACHE="$T/mhome/Library/Caches/Wheel/remote/$B_ID"
for _ in $(seq 1 50); do link "$REAL/clip.mp4" menu > "$T/link-https.out" 2>&1; grep -q '"link_menu"' "$T/link-https.out" && break; sleep 0.2; done
link "$REAL/clip.mp4" menu open-default > /dev/null
[ "$(until_true 15 "any(c['local'] == '$PINCACHE$REAL/clip.mp4' and not c['busy'] for c in d['opened_files']['copies'])")" = True ] && cmp -s "$PINCACHE$REAL/clip.mp4" "$P/clip.mp4" && pass "Open on B's video over a pinned route copies it to this Mac" || fail "pinned video: $(debug GET "/state?window=$W2" | field "d['opened_files']")"
[ "$(debug GET "/state?window=$W2" | field "d['opened_files']['last_stream']")" = None ] && pass "no link is signed for the pinned route's video" || fail "a link was signed: $(debug GET "/state?window=$W2" | field "d['opened_files']['last_stream']")"

# What the window held at the end, its log included, for reading a failure.
debug GET "/state?window=$W2" > "$T/state.json"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED (the window's last state: $T/state.json)"
exit "$FAILS"
