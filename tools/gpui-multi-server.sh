#!/bin/bash
# Check wheel-2aln.8 (ADR-0057): the GPUI Mac app keeps one connection per wheeld, shared by its
# windows, and pairs with a remote wheeld. Two throwaway wheelds: A, the app's local one, and B with
# its remote listener on 127.0.0.1. The hidden app (never shown, never focused) is driven through
# its debug server: it pairs with B's code (POST /servers/pair), opens a window on B
# (POST /servers/window) and a second window on A. Then:
#   - with a dead address ahead of B's (ADR-0062), B's window passes over it and the app
#     remembers B's address as the one that answered;
#   - A's `wheel client ls` lists one client holding both A windows, B's lists one holding B's;
#   - closing one A window drops only its view from A's list and leaves B's alone;
#   - killing B leaves only B's window Down, drawn at link_opacity 0.5, and A's windows connected.
#   - (wheel-cyl8) a server a window leaves stays loaded: after A -> B -> A, A's browser page has not
#     loaded again, no agent was attached again, nothing was reset, and what its agent said while
#     the window showed B is there; its plugin pane keeps its script state; B dying while not shown
#     touches only what is held of B.
#   - (wheel-2aln.18) relaunched with B's credential gone from the Keychain, the app leaves B's
#     saved window closed and keeps its record in windows.json; relaunched with B unpaired, it
#     drops the record.
#   - the session menu (wheel-2aln.9): with one server today's rows then Add Remote Host… and no mark;
#     with two a heading per server, the session button's mark and Settings naming the server;
#     pressing B's session moves the window to B (B lists it, A drops it, windows.json names B);
#     New Session on this Mac from that window makes the session on A and moves the window back;
#     a press on the other host's tab in the sidebar never draws the window with no session or
#     space between the two hosts, keeps hearing A while B has not answered, stays on A when
#     a press on A's tab follows, and still moves to B after a focus request on A (wheel-k25p).
#   - (ADR-0062, through this Mac's sshd when it needs no prompt) a host whose address is
#     ssh://127.0.0.1 shows B's space through ssh's forward, which ends when the app is killed.
#   - the Add Remote Host panel refuses a bare name and an ssh:// address with no login, asks an
#     https:// address for its code and pairs at the typed name under the code's pin, refuses an
#     address already saved, keeps a cancelled attempt's result out of a later panel,
#     adds an ssh:// login's address to B, and refuses an address already saved.
# The server list goes to a scratch file (WHEEL_GPUI_SERVERS_FILE); the credential goes to the
# login Keychain under "Wheel App Server" and B's id, and the cleanup deletes it. Prints PASS or
# FAIL per check; kills what it starts by pid.
#
# SHOTS=<dir> also draws B's window to <dir>/b-up.png before B is killed and b-down.png after, and
# the first window's session menu with one server and with two, and its Settings with two.
#
#   tools/gpui-multi-server.sh [path to Wheel Dev.app]   # default clients/gpui/target/app/Wheel Dev.app; run after `clients/gpui/tools/build.py dev`
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
. "$ROOT/tools/fixtures/plugins/clock-copy.sh"
T=${MS_DIR:-/private/tmp/claude/wheel/gpui-multi-server}
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
cleanup() {
  [ -n "${B_ID:-}" ] && security delete-generic-password -s "Wheel App Server" -a "$B_ID" > /dev/null 2>&1
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  sleep 0.5
  for p in "${PIDS[@]}"; do kill -9 "$p" 2>/dev/null; done
  pkill -f "$T/.*backend.py" 2>/dev/null
}
trap cleanup EXIT

# start <dir> <local port> [remote port]: a wheeld; with a remote port it listens there too.
start() {
  mkdir -p "$1/support" "$1/logs"
  if [ -n "${3:-}" ]; then printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$3" > "$1/machine.toml"; else : > "$1/machine.toml"; fi
  printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" >> "$1/machine.toml"
  "$WHEELD" --listen "127.0.0.1:$2" --support-dir "$1/support" --machine-file "$1/machine.toml" \
    --log-dir "$1/logs" --cli "$WHEEL" >> "$1/wheeld.out" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 1 100); do
    [ -f "$1/support/token" ] && nc -z 127.0.0.1 "$2" > /dev/null 2>&1 && { [ -z "${3:-}" ] || nc -z 127.0.0.1 "$3" > /dev/null 2>&1; } && return
    sleep 0.2
  done
  echo "wheeld in $1 never listened"
}
# on <dir> <port> <args...>: a command on that wheeld's local listener.
on() { local d=$1 p=$2; shift 2; env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$p/ws" --token-file "$d/support/token" "$@"; }
# debug <method> <path> [body]: one debug-server request to the hidden app.
debug() { curl -s -X "$1" -H "Authorization: Bearer $(cat "$T/a/support/token")" ${3:+--data-binary "$3"} "http://127.0.0.1:$DEBUG$2"; }
field() { python3 -c "import json,sys; d=json.load(sys.stdin); print(eval(sys.argv[1]))" "$1"; }
# windows_of <dir> <port>: every client's windows that wheeld lists (the app is "mac" on its local wheeld and its paired name on a remote one), as "<client count> <window ids…>".
windows_of() { on "$1" "$2" client ls --json | python3 -c '
import json, sys
cs = json.load(sys.stdin)
print(len(cs), " ".join(sorted(w["window"] for c in cs for w in c.get("windows", []))))'; }

rm -rf "$T"
mkdir -p "$T"
AL=$(port); BL=$(port); BR=$(port); DEBUG=$(port)
start "$T/a" "$AL"
start "$T/b" "$BL" "$BR"
B_ID=$(on "$T/b" "$BL" status --json | field "d['host']['id']")
SA=$(on "$T/a" "$AL" space new --dir "$T" --name only-on-a)
SB=$(on "$T/b" "$BL" space new --dir "$T" --name only-on-b)

# launch_app <log> [args…]: the hidden app on A, its pid in APP_PID, waited on until its debug server answers.
launch_app() {
  local log=$1; shift
  WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" \
    WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows.json" \
    "$APP/Contents/MacOS/Wheel" "$@" > "$log" 2>&1 &
  APP_PID=$!
  PIDS+=($APP_PID)
  for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done
}
launch_app "$T/app.out" --space "$SA"
W1=$(debug GET /state | field "d['window']")

# One server: today's rows plus Add Remote Host…, no heading, the icon-only session button.
debug POST "/titlemenu?window=$W1&action=open&menu=session" > /dev/null
M1=$(debug GET "/state?window=$W1")
[ "$(echo "$M1" | field "[r['id'] for r in d['title']['menu']['rows']][-4:]")" = "['new-session', 'rename-session', 'close-session', 'add-server']" ] && [ "$(echo "$M1" | field "any(r['heading'] for r in d['title']['menu']['rows'])")" = False ] && pass "one server: the session menu reads as before, then Add Remote Host…" || fail "one-server menu: $(echo "$M1" | field "d['title']['menu']")"
[ "$(echo "$M1" | field "[c['icon'] for c in d['title']['row'] if c['id'] == 'session']")" = "['rectangle.stack']" ] && pass "one server: the session button has no server mark" || fail "one-server session button: $(echo "$M1" | field "[c for c in d['title']['row'] if c['id'] == 'session']")"
[ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && debug POST "/window/snapshot?window=$W1&path=$SHOTS/menu-one-server.png" > /dev/null
debug POST "/titlemenu?window=$W1&action=close" > /dev/null

PAIRED=$(debug POST "/servers/pair?name=gpui-check" "$(on "$T/b" "$BL" remote pair --address 127.0.0.1)")
[ "$(echo "$PAIRED" | field "d.get('id')")" = "$B_ID" ] && pass "the app pairs with B ($B_ID)" || fail "pairing: $PAIRED"
grep -q "\"$B_ID\"" "$T/servers.json" && ! grep -qi credential "$T/servers.json" && pass "servers.json lists B and holds no credential" || fail "servers.json: $(cat "$T/servers.json" 2>&1)"
security find-generic-password -s "Wheel App Server" -a "$B_ID" > /dev/null 2>&1 && pass "B's credential is in the Keychain" || fail "B's credential is in the Keychain"

# A server is a label and ordered addresses (ADR-0062). Relaunched with an ssh address (no route
# built yet) and a dead one ahead of B's, the dead one marked as the last to answer, B's window
# passes over both, reaches B, and the app remembers B's address. No saved window comes back, so
# W1 is again the launch's one window.
B_URL="wss://127.0.0.1:$BR/ws"
python3 - "$T/servers.json" "wss://127.0.0.1:$(port)/ws" <<'PY'
import json, sys
path, dead = sys.argv[1], sys.argv[2]
servers = json.load(open(path))
real = servers[0]["addresses"][0]
servers[0]["addresses"] = [{"route": "ssh", "url": "ssh://me@127.0.0.1"}, {"route": "https", "url": dead, "fingerprint": real["fingerprint"]}, real]
servers[0]["answered"] = dead
json.dump(servers, open(path, "w"), indent=2)
PY
kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
rm -f "$T/windows.json"
launch_app "$T/app-addresses.out" --space "$SA"
W1=$(debug GET /state | field "d['window']")
W2=$(debug POST "/servers/window?server=$B_ID" | field "d.get('window')")
debug POST "/action?id=new-window" > /dev/null
W3=
for _ in $(seq 1 50); do
  W3=$(debug GET /state | field "' '.join(sorted(w['id'] for w in d['window_info']['windows']['windows'] if w['id'] != '$W1'))")
  [ -n "$W3" ] && break
  sleep 0.2
done
for _ in $(seq 1 50); do
  [ "$(debug GET "/state?window=$W2" | field "d['connection']")" = connected ] && [ "$(debug GET "/state?window=$W2" | field "d['active']")" = "$SB" ] && break
  sleep 0.2
done
STATE2=$(debug GET "/state?window=$W2")
[ "$(echo "$STATE2" | field "d['window_server']")" = "$B_ID" ] && [ "$(echo "$STATE2" | field "d['active']")" = "$SB" ] && pass "window $W2 shows B's space $SB" || fail "window $W2: server $(echo "$STATE2" | field "d['window_server']"), active $(echo "$STATE2" | field "d['active']")"
[ "$(field "d[0].get('answered')" < "$T/servers.json")" = "$B_URL" ] && pass "the window passed over the dead address and the app remembers B's" || fail "servers.json after the dead address: $(cat "$T/servers.json")"
echo "$STATE2" | field "[s['name'] for s in d['spaces']]" | grep -q only-on-a && fail "B's window lists none of A's spaces" || pass "B's window lists none of A's spaces"
[ -n "$W3" ] && [ "$(debug GET "/state?window=$W3" | field "d['window_server']")" = local ] && pass "window $W3 opens on A" || fail "a second window on A: '$W3'"
sleep 1

LA=$(windows_of "$T/a" "$AL"); LB=$(windows_of "$T/b" "$BL")
[ "$LA" = "1 $(printf '%s\n' "$W1" "$W3" | sort | tr '\n' ' ' | sed 's/ $//')" ] && pass "A lists one client holding $W1 and $W3" || fail "A's client ls: $LA"
[ "$LB" = "1 $W2" ] && pass "B lists one client holding $W2" || fail "B's client ls: $LB"

debug POST "/action?id=close-window&window=$W3" > /dev/null
for _ in $(seq 1 50); do [ "$(windows_of "$T/a" "$AL")" = "1 $W1" ] && break; sleep 0.2; done
LA=$(windows_of "$T/a" "$AL"); LB=$(windows_of "$T/b" "$BL")
[ "$LA" = "1 $W1" ] && pass "closing $W3 drops only its view from A" || fail "after closing $W3, A lists: $LA"
[ "$LB" = "1 $W2" ] && pass "B still lists $W2" || fail "after closing $W3, B lists: $LB"

# The same palette accepts fuzzy commands and typed categories before entering folder browsing.
debug POST "/palette?action=open&mode=root&window=$W1" >/dev/null
local_palette() { debug GET "/state?window=$W1" | field "$1"; }
[ "$(local_palette "d['palette'].get('rows')")" = "[]" ] && pass "the root palette opens neutral" || fail "the root palette showed results before input"
debug POST "/palette?action=type&window=$W1&text=sidebar%20toggle" >/dev/null
FUZZY_ROWS=$(local_palette "d['palette'].get('rows', [])")
[[ "$FUZZY_ROWS" == "['action:toggle-sidebar'"* ]] && pass "reordered fuzzy terms find Toggle Sidebar" || fail "reordered fuzzy results: $FUZZY_ROWS"
debug POST "/palette?action=type&window=$W1&text=%3F" >/dev/null
[ "$(local_palette "'category:folders' in d['palette'].get('rows', [])")" = True ] && pass "typing ? discovers the Folders category" || fail "the root palette did not list Folders"
debug POST "/palette?action=type&window=$W1&text=spaces%3A%20only-on-a" >/dev/null
[ "$(local_palette "d['palette'].get('rows', [])")" = "['space:$SA']" ] && pass "a typed category narrows the search" || fail "typed Spaces category did not narrow the search"
debug POST "/palette?action=close&window=$W1" >/dev/null

# Open Folder uses the picker on both hosts and offers Finder only on the local Mac.
debug POST "/action?id=open-folder&window=$W1" >/dev/null
[ "$(debug GET "/state?window=$W1" | field "(d['palette'].get('query'), d['palette'].get('choose_in_finder'))")" = "('~/', True)" ] && pass "local Open Folder starts at home and offers Finder" || fail "local Open Folder did not show the picker with Finder"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/folder-picker-local.png" >/dev/null
debug POST "/palette?action=close&window=$W1" >/dev/null

# A remote window can browse and open a directory on B without invoking the Mac's folder panel.
PROJECTS="$T/b/picker"
NESTED="$PROJECTS/team/project"
mkdir -p "$NESTED"
picker() { debug GET "/state?window=$W2" | field "$1"; }
debug POST "/action?id=open-folder&window=$W2" >/dev/null
[ "$(picker "(d['palette'].get('query'), d['palette'].get('choose_in_finder'))")" = "('~/', False)" ] && pass "remote Open Folder starts at the host's home without Finder" || fail "remote Open Folder showed the wrong picker"
debug POST "/palette?action=close&window=$W2" >/dev/null
debug POST "/palette?action=open&mode=root&window=$W2" >/dev/null
debug POST "/palette?action=type&window=$W2&text=$PROJECTS/" >/dev/null
for _ in $(seq 1 50); do
  [ "$(picker "d['palette'].get('rows', [])[:1]")" = "['folder:$PROJECTS/team']" ] && break
  sleep 0.2
done
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W2&path=$SHOTS/folder-picker.png" >/dev/null
debug POST "/palette?action=run&window=$W2" >/dev/null
for _ in $(seq 1 50); do
  [ "$(picker "d['palette'].get('rows', [])[:1]")" = "['folder:$NESTED']" ] && break
  sleep 0.2
done
[ "$(picker "d['palette'].get('query')")" = "$PROJECTS/team/" ] && [ "$(picker "d['active']")" = "$SB" ] && pass "choosing a remote folder browses deeper without creating a space" || fail "browsing a remote folder changed the active space or did not enter the folder"
debug POST "/palette?action=run&window=$W2" >/dev/null
for _ in $(seq 1 50); do
  [ "$(picker "d['palette'].get('query')")" = "$NESTED/" ] && break
  sleep 0.2
done
# An empty folder is still a destination, even when no child rows are available.
for _ in $(seq 1 50); do
  [ "$(picker "d['palette'].get('folder_to_open')")" = "$NESTED" ] && break
  sleep 0.2
done
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W2&path=$SHOTS/folder-picker-empty.png" >/dev/null
debug POST "/key?window=$W2&keys=cmd%2Benter" >/dev/null
for _ in $(seq 1 50); do
  PICKED=$(picker "next((s['id'] for s in d['spaces'] if s['cwd'] == '$NESTED' and s['id'] == d['active']), '')")
  [ -n "$PICKED" ] && break
  sleep 0.2
done
if [ -n "$PICKED" ] && [ "$(picker "d['active']")" = "$PICKED" ] && ! on "$T/a" "$AL" space ls | grep -Fq "$NESTED"; then
  pass "Open Folder creates and shows the nested space on B"
else
  fail "opening the nested remote folder did not create and focus a space on B"
fi
[ -z "$PICKED" ] || on "$T/b" "$BL" space close "$PICKED" >/dev/null
debug POST "/palette?action=close&window=$W2" >/dev/null

# Two servers: the session menu groups by server (wheel-2aln.9).
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "sum(1 for g in d['directory'] if g['up'])")" = 2 ] && break; sleep 0.2; done
debug POST "/titlemenu?window=$W1&action=open&menu=session" > /dev/null
M2=$(debug GET "/state?window=$W1")
[ "$(echo "$M2" | field "[r['id'] for r in d['title']['menu']['rows'] if r['heading']]")" = "['server:local', 'server:$B_ID']" ] && pass "two servers: a heading per server, this Mac first" || fail "two-server headings: $(echo "$M2" | field "[r['id'] for r in d['title']['menu']['rows']]")"
B_ROW=$(echo "$M2" | field "next(r['id'] for r in d['title']['menu']['rows'] if r['id'].startswith('session:$B_ID:'))")
[ -n "$B_ROW" ] && pass "B's sessions are listed under its heading ($B_ROW)" || fail "no session row of B"
[ "$(echo "$M2" | field "[c['icon'] for c in d['title']['row'] if c['id'] == 'session']")" = "['laptopcomputer']" ] && pass "two servers: the session button carries this Mac's mark" || fail "two-server session button: $(echo "$M2" | field "[c for c in d['title']['row'] if c['id'] == 'session']")"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/menu-two-servers.png" > /dev/null
A_NAME=$(echo "$M2" | field "d['directory'][0]['name']")
debug POST "/titlemenu?window=$W1&action=close" > /dev/null
debug POST "/title?window=$W1&id=settings" > /dev/null
[ "$(debug GET "/state?window=$W1" | field "d['settings']['title']")" = "Settings · $A_NAME" ] && pass "Settings names the window's server ($A_NAME)" || fail "settings title: $(debug GET "/state?window=$W1" | field "d['settings']")"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/settings-two-servers.png" > /dev/null
debug POST "/title?window=$W1&id=settings" > /dev/null
debug POST "/rename?window=$W1&kind=server&action=begin" > /dev/null
[ "$(debug GET "/state?window=$W1" | field "d['window_info']['name_edit']['target']")" = server ] && pass "Add Remote Host… opens its card" || fail "Add Remote Host card: $(debug GET "/state?window=$W1" | field "d['window_info']['name_edit']")"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/add-server.png" > /dev/null
debug POST "/rename?window=$W1&kind=server&action=cancel" > /dev/null

# The sidebar lists both machines, each with its sessions and tabs; a press on B's tab moves W1
# there, and a press on this Mac's tab moves it back.
debug POST "/sidebar?window=$W1&open=true" > /dev/null
SIDE=$(debug GET "/state?window=$W1")
[ "$(echo "$SIDE" | field "[h['host'] for h in d['sidebar']['hosts']]")" = "['local', '$B_ID']" ] && pass "the sidebar heads this Mac, then B" || fail "sidebar hosts: $(echo "$SIDE" | field "d['sidebar']['hosts']")"
[ "$(echo "$SIDE" | field "[(t['host'], t['id']) for t in d['sidebar']['away']]")" = "[('$B_ID', '$SB')]" ] && pass "B's tab is listed under B" || fail "away tabs: $(echo "$SIDE" | field "d['sidebar']['away']")"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/sidebar-two-servers.png" > /dev/null
# press_sampled <host> <space>: presses a tab and samples the window's state until it shows that
# host's space; prints the samples in which it held no session or no space (wheel-k25p).
press_sampled() {
  python3 - "$DEBUG" "$(cat "$T/a/support/token")" "$W1" "$1" "$2" <<'PY'
import json, sys, time, urllib.request
port, token, window, host, space = sys.argv[1:]
ask = lambda path, method="GET": urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{port}{path}", method=method, headers={"Authorization": f"Bearer {token}"}))
ask(f"/sidebarpress?window={window}&host={host}&space={space}", "POST")
t0, empty = time.monotonic(), []
while time.monotonic() - t0 < 10:
    d = json.load(ask(f"/state?window={window}"))
    if not d["sessions"] or not d["active"]:
        empty.append(f"{(time.monotonic() - t0) * 1000:.0f} ms on {d['window_server']}")
    if (d["window_server"], d["active"]) == (host, space):
        break
print(", ".join(empty))
PY
}
# A press on B's tab while B does not answer (stopped) leaves the window live on A, and a press on
# A's tab then keeps it there after B answers (wheel-k25p).
B_PID=${PIDS[1]}
kill -STOP "$B_PID"
debug POST "/sidebarpress?window=$W1&host=$B_ID&space=$SB" > /dev/null
SA2=$(on "$T/a" "$AL" space new --dir "$T" --name made-while-waiting)
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "'$SA2' in [s['id'] for s in d['spaces']]")" = True ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$W1" | field "(d['window_server'], '$SA2' in [s['id'] for s in d['spaces']])")" = "('local', True)" ] && pass "waiting on B, the window still hears A (a new space reached it)" || fail "waiting on B: $(debug GET "/state?window=$W1" | field "(d['window_server'], [s['id'] for s in d['spaces']])")"
debug POST "/sidebarpress?window=$W1&host=local&space=$SA" > /dev/null
kill -CONT "$B_PID"
sleep 2
[ "$(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")" = "('local', '$SA')" ] && pass "a press on A's tab drops the switch B never answered" || fail "after B answered late: $(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")"
# A focus request on A while the switch waits is not the person's choice: the switch goes on. A
# second window, which has not loaded B either; it presses B's second space, so a first visit lands
# on the space pressed.
SB2=$(on "$T/b" "$BL" space new --dir "$T" --name second-on-b)
debug POST "/action?id=new-window" > /dev/null
W4=
for _ in $(seq 1 50); do
  W4=$(debug GET /state | field "next((w['id'] for w in d['window_info']['windows']['windows'] if w['id'] not in ('$W1', '$W2')), '')")
  [ -n "$W4" ] && break
  sleep 0.2
done
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W4" | field "d['connection']")" = connected ] && break; sleep 0.2; done
debug POST "/sidebar?window=$W4&open=true" > /dev/null
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W4" | field "any(t['id'] == '$SB2' for t in d['sidebar']['away'])")" = True ] && break; sleep 0.2; done
kill -STOP "$B_PID"
debug POST "/sidebarpress?window=$W4&host=$B_ID&space=$SB2" > /dev/null
on "$T/a" "$AL" space focus "$SA2" > /dev/null
sleep 0.5
kill -CONT "$B_PID"
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W4" | field "d['window_server']")" = "$B_ID" ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$W4" | field "(d['window_server'], d['active'])")" = "('$B_ID', '$SB2')" ] && pass "a focus request on A leaves the switch to B in place" || fail "after A's focus request: $(debug GET "/state?window=$W4" | field "(d['window_server'], d['active'])")"
debug POST "/action?id=close-window&window=$W4" > /dev/null
for _ in $(seq 1 50); do [ "$(windows_of "$T/b" "$BL")" = "1 $W2" ] && break; sleep 0.2; done
[ "$(windows_of "$T/b" "$BL")" = "1 $W2" ] && ! windows_of "$T/a" "$AL" | grep -q "$W4" && pass "closing a window with two servers loaded drops it from both" || fail "after closing $W4: A $(windows_of "$T/a" "$AL"), B $(windows_of "$T/b" "$BL")"

EMPTY=$(press_sampled "$B_ID" "$SB")
[ -z "$EMPTY" ] && pass "the move to B never draws an empty window" || fail "the move to B drew an empty window at: $EMPTY"
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")" = "('$B_ID', '$SB')" ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")" = "('$B_ID', '$SB')" ] && pass "pressing B's tab shows it in $W1" || fail "after B's tab: $(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")"
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "any(t['id'] == '$SA' for t in d['sidebar']['away'])")" = True ] && break; sleep 0.2; done
EMPTY=$(press_sampled local "$SA")
[ -z "$EMPTY" ] && pass "the move back never draws an empty window" || fail "the move back drew an empty window at: $EMPTY"
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")" = "('local', '$SA')" ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")" = "('local', '$SA')" ] && pass "pressing this Mac's tab moves $W1 back" || fail "after A's tab: $(debug GET "/state?window=$W1" | field "(d['window_server'], d['active'])")"
# (wheel-cyl8) A server the window leaves stays loaded.
mkdir -p "$T/site" && echo "<h1>kept</h1>" > "$T/site/index.html"
HTTP=$(port)
python3 -m http.server "$HTTP" --bind 127.0.0.1 -d "$T/site" > "$T/http.out" 2>&1 &
PIDS+=($!)
P0=$(on "$T/a" "$AL" pane ls | awk -v s="$SA" '$1 == s {print $2; exit}')
on "$T/a" "$AL" pane start "$P0" agent --agent claude > "$T/start.txt" 2>&1
PB=$(on "$T/a" "$AL" pane split "$P0" right)
on "$T/a" "$AL" pane kind "$PB" browser --page "http://127.0.0.1:$HTTP/" > /dev/null
PT=$(on "$T/a" "$AL" pane run "$P0" "echo kept")
AG=$(on "$T/a" "$AL" status --json | python3 -c '
import json, sys
def find(v):
    if isinstance(v, dict):
        if v.get("id") == sys.argv[1] and v.get("agent"): return v["agent"]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            if (r := find(x)): return r
print(find(json.load(sys.stdin)))' "$P0")
on "$T/a" "$AL" agent send "$AG" "first" > "$T/send1.txt" 2>&1
mkdir -p "$T/.wheel/plugins" && clock_copy "$T/.wheel/plugins/clock"
PP=$(on "$T/a" "$AL" pane split "$PB" down)
on "$T/a" "$AL" pane kind "$PP" plugin --plugin clock --plugin-pane main > /dev/null
# plugin_facts: the plugin pane's "(error, reloads, what its Echo button set)".
plugin_facts() { debug POST "/plugin?window=$W1&pane=$PP&action=state" | field "(d.get('error'), d.get('reloads'), next((t for t in (c.get('text', '') for c in d.get('components', []) if isinstance(c, dict)) if t.startswith('result:')), None))"; }
for _ in $(seq 1 75); do debug POST "/plugin?window=$W1&pane=$PP&action=press&component=root/Button0" | grep -q . ; [[ "$(plugin_facts)" == *"result: "* ]] && break; sleep 0.4; done
sleep 1
PLUGIN_BEFORE=$(plugin_facts)
[[ "$PLUGIN_BEFORE" == *"result: "* ]] && pass "A's plugin pane holds script state $PLUGIN_BEFORE" || fail "A's plugin pane: $PLUGIN_BEFORE"
# held <server> <expression on l>: what W1 holds of that server.
held() { debug GET "/state?window=$W1" | field "(lambda l: $2)(next(l for l in d['loaded_servers'] if l['server'] == '$1'))"; }
for _ in $(seq 1 75); do [ "$(held local "l['transcripts'].get('$AG', 0) > 0 and len(l['loads'].get('$PB') or []) > 0 and l['terminals'] > 0")" = True ] && break; sleep 0.2; done
sleep 1
facts() { held local "(l['resets'], l['attaches'], l['loads'].get('$PB'), l['terminals'])"; }
BEFORE=$(facts); ROWS=$(held local "l['transcripts'].get('$AG', 0)")
echo "A before the switch: (resets, attaches, browser loads, terminals) $BEFORE, agent rows $ROWS"
debug POST "/title?window=$W1&id=settings" > /dev/null
press_sampled "$B_ID" "$SB" > /dev/null
[ "$(held local "l['shown']")" = False ] && pass "A stays loaded while the window shows B" || fail "held of A on B: $(debug GET "/state?window=$W1" | field "d.get('loaded_servers')")"
windows_of "$T/a" "$AL" | grep -q "$W1" && fail "A still lists $W1 while it shows B" || pass "A lists no view of $W1 while it shows B"
on "$T/a" "$AL" agent send "$AG" "second" > "$T/send2.txt" 2>&1
for _ in $(seq 1 75); do [ "$(held local "l['transcripts'].get('$AG', 0) > $ROWS")" = True ] && break; sleep 0.2; done
[ "$(held local "l['transcripts'].get('$AG', 0) > $ROWS")" = True ] && pass "A's agent keeps streaming into what is held of it" || fail "A's rows stayed at $(held local "l['transcripts']")"
press_sampled local "$SA" > /dev/null
sleep 1
AFTER=$(facts)
[ "$AFTER" = "$BEFORE" ] && pass "back on A: nothing reset, attached or loaded again $AFTER" || fail "back on A: $AFTER, before $BEFORE"
[ "$(debug GET "/state?window=$W1" | field "(d['panes'].get('$P0') or {}).get('last_reply') is not None")" = True ] && pass "A's reply is drawn on return" || fail "no reply in $P0: $(debug GET "/state?window=$W1" | field "d['panes'].get('$P0')")"
[ "$(debug GET "/state?window=$W1" | field "d['settings'].get('open')")" != True ] && pass "back on A, no panel left open over the grid" || fail "settings still open on return: $(debug GET "/state?window=$W1" | field "d['settings']")"
PLUGIN_AFTER=$(plugin_facts)
[ "$PLUGIN_AFTER" = "$PLUGIN_BEFORE" ] && pass "back on A: the plugin pane kept its script state $PLUGIN_AFTER" || fail "plugin pane back on A: $PLUGIN_AFTER, before $PLUGIN_BEFORE"
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W1&path=$SHOTS/back-on-a.png" > /dev/null

debug POST "/sidebar?window=$W1&open=false" > /dev/null

# Pressing B's session moves W1 to B.
debug POST "/titlemenu?window=$W1&action=open&menu=session" > /dev/null
debug POST "/titlemenu?window=$W1&action=select&item=$B_ROW" > /dev/null
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "d['window_server']")" = "$B_ID" ] && [ "$(debug GET "/state?window=$W1" | field "d['active']")" = "$SB" ] && break; sleep 0.2; done
S1B=$(debug GET "/state?window=$W1")
[ "$(echo "$S1B" | field "d['window_server']")" = "$B_ID" ] && [ "$(echo "$S1B" | field "d['active']")" = "$SB" ] && [ "$(echo "$S1B" | field "d['connection']")" = connected ] && pass "pressing B's session shows B's space $SB in $W1" || fail "after B's session row, $W1: $(echo "$S1B" | field "d['window_server'], d['active'], d['connection']")"
for _ in $(seq 1 50); do [ "$(windows_of "$T/b" "$BL")" = "1 $(printf '%s\n' "$W1" "$W2" | sort | tr '\n' ' ' | sed 's/ $//')" ] && break; sleep 0.2; done
windows_of "$T/a" "$AL" | grep -q "$W1" && fail "A still lists $W1: $(windows_of "$T/a" "$AL")" || pass "A no longer lists $W1"
[ "$(windows_of "$T/b" "$BL")" = "1 $(printf '%s\n' "$W1" "$W2" | sort | tr '\n' ' ' | sed 's/ $//')" ] && pass "B lists $W1 beside $W2" || fail "B's client ls: $(windows_of "$T/b" "$BL")"
# A saved record names no window id: with W1 moved, both main windows' records name B.
on_b_saved() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(sum(1 for w in d.get('windows', []) if w.get('server') == sys.argv[2]))" "$T/windows.json" "$B_ID" 2>/dev/null; }
for _ in $(seq 1 50); do [ "$(on_b_saved)" = 2 ] && break; sleep 0.2; done
[ "$(on_b_saved)" = 2 ] && pass "windows.json saves $W1's record on B beside $W2's" || fail "windows.json: $(cat "$T/windows.json" 2>&1 | head -c 600)"

# New Session on this Mac, asked from W1 while it shows B: A makes it and W1 moves back to show it.
count() { on "$1" "$2" session ls --json | python3 -c 'import json,sys; d=json.load(sys.stdin); print(len(d if isinstance(d, list) else d.get("sessions", [])))'; }
NA=$(count "$T/a" "$AL")
debug POST "/titlemenu?window=$W1&action=open&menu=session" > /dev/null
debug POST "/titlemenu?window=$W1&action=select&item=new-session:local" > /dev/null
for _ in $(seq 1 50); do [ "$(count "$T/a" "$AL")" -gt "$NA" ] && [ "$(debug GET "/state?window=$W1" | field "d['window_server']")" = local ] && break; sleep 0.2; done
NEW=$(on "$T/a" "$AL" session ls --json | python3 -c 'import json,sys; d=json.load(sys.stdin); d=d if isinstance(d, list) else d.get("sessions", []); print(d[-1]["id"])')
[ "$(count "$T/a" "$AL")" -gt "$NA" ] && pass "New Session on this Mac makes a session on A ($NEW)" || fail "A's sessions stayed at $NA"
S1A=$(debug GET "/state?window=$W1")
[ "$(echo "$S1A" | field "d['window_server']")" = local ] && [ "$(echo "$S1A" | field "d['session']")" = "$NEW" ] && pass "$W1 moves back to A and shows the new session" || fail "after New Session on A, $W1: $(echo "$S1A" | field "d['window_server'], d['session']")"

debug POST "/titlemenu?window=$W1&action=open&menu=session" > /dev/null
debug POST "/titlemenu?window=$W1&action=select&item=session:local:$NEW" > /dev/null
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$W1" | field "d['window_server']")" = local ] && [ "$(debug GET "/state?window=$W1" | field "d['connection']")" = connected ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$W1" | field "d['window_server']")" = local ] && pass "$W1 goes back to A from the menu" || fail "back to A: $(debug GET "/state?window=$W1" | field "d['window_server'], d['session']")"

[ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && debug POST "/window/snapshot?window=$W2&path=$SHOTS/b-up.png" > /dev/null
kill "${PIDS[1]}" 2>/dev/null; wait "${PIDS[1]}" 2>/dev/null
for _ in $(seq 1 50); do debug GET "/state?window=$W2" | field "d['connection']" | grep -q unreachable && break; sleep 0.2; done
S1=$(debug GET "/state?window=$W1"); S2=$(debug GET "/state?window=$W2")
[ -n "${SHOTS:-}" ] && debug POST "/window/snapshot?window=$W2&path=$SHOTS/b-down.png" > /dev/null
echo "$S2" | field "d['connection']" | grep -q unreachable && [ "$(echo "$S2" | field "d['link_opacity']")" = 0.5 ] && pass "B's window reads Down at link_opacity 0.5" || fail "B's window: $(echo "$S2" | field "d['connection'], d['link_opacity']")"
[ "$(echo "$S1" | field "d['connection']")" = connected ] && [ "$(echo "$S1" | field "d['link_opacity']")" = 1.0 ] && pass "A's window stays connected at link_opacity 1.0" || fail "A's window: $(echo "$S1" | field "d['connection'], d['link_opacity']")"
[ "$(held "$B_ID" "l['link'].startswith('Down')")" = True ] && [ "$(held local "(l['resets'], l['link'])")" = "(0, 'Up')" ] && pass "B dying while not shown marks only what is held of B" || fail "held after B died: $(echo "$S1" | field "d['loaded_servers']")"

# Relaunch with B's credential unreadable: B's saved window stays closed, and its record stays in
# windows.json through the writes the relaunch makes. Then unpaired: the record goes.
# saved_on_b: how many of windows.json's main windows name B.
saved_on_b() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(sum(1 for w in d.get('windows', []) if w.get('server') == sys.argv[2]))" "$T/windows.json" "$B_ID" 2>/dev/null; }
BEFORE=$(saved_on_b)
kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
security delete-generic-password -s "Wheel App Server" -a "$B_ID" > /dev/null 2>&1
launch_app "$T/app-no-credential.out"
debug POST "/action?id=new-window" > /dev/null
for _ in $(seq 1 50); do [ "$(debug GET /state | field "len(d['window_info']['windows']['windows'])")" -ge 2 ] && break; sleep 0.2; done
sleep 1
grep -q "a saved window on $B_ID stays closed" "$T/app-no-credential.out" && [ "$(debug GET /state | field "sum(1 for w in d['window_info']['windows']['windows'] if w.get('server') == '$B_ID')")" = 0 ] && pass "with B's credential unreadable, B's saved window stays closed" || fail "no-credential launch: $(grep 'saved window' "$T/app-no-credential.out"), windows $(debug GET /state | field "d['window_info']['windows']['windows']")"
[ "$BEFORE" -ge 1 ] && [ "$(saved_on_b)" = "$BEFORE" ] && pass "windows.json keeps B's $BEFORE record(s) through the relaunch's writes" || fail "B's records went from $BEFORE to $(saved_on_b): $(head -c 600 "$T/windows.json")"
kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
echo '[]' > "$T/servers.json"
launch_app "$T/app-unpaired.out"
debug POST "/action?id=new-window" > /dev/null
sleep 2
grep -q "a saved window on $B_ID is dropped" "$T/app-unpaired.out" && [ "$(saved_on_b)" = 0 ] && pass "with B unpaired, windows.json drops B's records" || fail "unpaired launch: $(grep 'saved window' "$T/app-unpaired.out"), B records $(saved_on_b)"

# The ssh:// route (ADR-0062), through this Mac's own sshd and the person's keys: a host whose one
# address is ssh://127.0.0.1, whose far end (WHEEL_SSH_REMOTE_WHEEL: this build, B's local listener)
# reports B. A window on it shows B's space through the tunnel, and the tunnel's ssh ends when the
# app does. Skipped when ssh to 127.0.0.1 needs a prompt.
if ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true > /dev/null 2>&1; then
  kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
  start "$T/b" "$BL" "$BR"
  printf '[{"id": "%s", "label": "viassh", "addresses": [{"route": "ssh", "url": "ssh://127.0.0.1"}], "enabled": true}]' "$B_ID" > "$T/servers.json"
  rm -f "$T/windows.json"
  tunnel() { pgrep -f "ssh .*127.0.0.1:[0-9]+:127.0.0.1:$BL 127.0.0.1"; }
  export WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$T/b/support/token'"
  launch_app "$T/app-ssh.out" --space "$SA"
  unset WHEEL_SSH_REMOTE_WHEEL
  WS=$(debug POST "/servers/window?server=$B_ID" | field "d.get('window')")
  for _ in $(seq 1 75); do [ "$(debug GET "/state?window=$WS" | field "d['connection']")" = connected ] && break; sleep 0.2; done
  SS=$(debug GET "/state?window=$WS")
  [ "$(echo "$SS" | field "d['connection']")" = connected ] && [ "$(echo "$SS" | field "d['window_server']")" = "$B_ID" ] && [ "$(echo "$SS" | field "d['active']")" = "$SB" ] && pass "a window on the ssh:// host shows B's space $SB through the tunnel" || fail "ssh window $WS: $(echo "$SS" | field "d.get('connection'), d.get('window_server'), d.get('active')") $(tail -3 "$T/app-ssh.out")"
  [ -n "$(tunnel)" ] && pass "the tunnel's ssh forwards to B's port" || fail "no tunnel ssh: $(pgrep -lf 'ssh .*-L')"
  kill -9 "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null
  for _ in $(seq 1 25); do [ -z "$(tunnel)" ] && break; sleep 0.2; done
  [ -z "$(tunnel)" ] && pass "the tunnel's ssh ends when the app is killed" || fail "the tunnel outlived the app: $(tunnel)"
else
  echo "SKIP ssh:// route: ssh to 127.0.0.1 needs a prompt"
fi

# The Add Remote Host panel (ADR-0062) takes an address: each form it refuses says why; an
# https:// address asks for B's pairing code and is dialled at the name typed, under the code's
# pin; one already saved is refused; a cancelled attempt never reaches a later panel; an ssh:// login
# (when ssh to 127.0.0.1 needs no prompt) adds B through its far end, and typing it again is
# refused as already saved.
nc -z 127.0.0.1 "$BL" > /dev/null 2>&1 || start "$T/b" "$BL" "$BR"
printf '[]' > "$T/servers.json"
rm -f "$T/windows.json"
export WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$T/b/support/token'"
launch_app "$T/app-panel.out" --space "$SA"
unset WHEEL_SSH_REMOTE_WHEEL
WP=$(debug GET /state | field "d['window']")
enc() { python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"; }
# panel <name>: commit <name> in the panel; prints its state afterwards (None once it closed).
panel() { debug POST "/rename?window=$WP&kind=server&action=commit&name=$(enc "$1")" > /dev/null; debug GET "/state?window=$WP" | field "d['window_info']['name_edit']"; }
edit_field() { debug GET "/state?window=$WP" | field "(d['window_info']['name_edit'] or {}).get('$1')"; }
debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
panel "box" > /dev/null
[ "$(edit_field error)" = "Type an ssh:// login or https:// address" ] && pass "the panel refuses a bare name" || fail "bare name: $(edit_field error)"
panel "ssh://127.0.0.1" > /dev/null
[ "$(edit_field error)" = "Add the login: ssh://you@127.0.0.1" ] && pass "the panel asks for the login an ssh:// address lacks" || fail "ssh with no login: $(edit_field error)"
panel "https://localhost:$BR" > /dev/null
[ "$(edit_field code_for)" = "https://localhost:$BR" ] && [ "$(edit_field draft)" = "" ] && pass "an https:// address asks for a code" || fail "https step: $(debug GET "/state?window=$WP" | field "d['window_info']['name_edit']")"
panel "" > /dev/null
[ "$(edit_field error)" = "Paste the pairing code first" ] && pass "an empty code is refused" || fail "empty code: $(edit_field error)"
panel "$(on "$T/b" "$BL" remote pair --address 127.0.0.1)" > /dev/null
for _ in $(seq 1 50); do [ "$(debug GET "/state?window=$WP" | field "d['window_info']['name_edit']")" = None ] && break; sleep 0.2; done
[ "$(debug GET "/state?window=$WP" | field "d['window_info']['name_edit']")" = None ] && [ "$(field "[a['url'] for s in d if s['id'] == '$B_ID' for a in s['addresses']]" < "$T/servers.json")" = "['wss://localhost:$BR/ws']" ] && pass "a code naming 127.0.0.1 pairs B at the typed name localhost" || fail "https pairing: $(edit_field error) $(cat "$T/servers.json")"
debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
panel "https://LOCALHOST" > /dev/null
echo "$(edit_field error)" | grep -q "already has this address" && pass "an https:// address already saved is refused" || fail "https already saved: $(edit_field error) $(edit_field code_for)"
debug POST "/rename?window=$WP&kind=server&action=cancel" > /dev/null
# An attempt the panel stopped waiting for (Escape during Connecting…) never writes into a
# panel opened after it.
debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
panel "ssh://me@192.0.2.1" > /dev/null
debug POST "/rename?window=$WP&kind=server&action=cancel" > /dev/null
debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
moved_on() { debug GET "/state?window=$WP" | grep -q "ended after the panel moved on"; }
for _ in $(seq 1 100); do moved_on && break; sleep 0.2; done
moved_on && [ "$(edit_field error)" = None ] && [ "$(edit_field busy)" = False ] && pass "a cancelled attempt's result leaves the reopened panel alone" || fail "stale attempt: error $(edit_field error), busy $(edit_field busy)"
debug POST "/rename?window=$WP&kind=server&action=cancel" > /dev/null
if ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true > /dev/null 2>&1; then
  LOGIN="ssh://$(id -un)@127.0.0.1"
  debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
  [ "$(panel "$LOGIN" | grep -c "'busy': True")" = 1 ] && pass "an ssh:// login reads Connecting… while ssh runs" || fail "ssh login was not busy: $(edit_field error)"
  for _ in $(seq 1 75); do [ "$(debug GET "/state?window=$WP" | field "d['window_info']['name_edit']")" = None ] && break; sleep 0.2; done
  [ "$(debug GET "/state?window=$WP" | field "d['window_info']['name_edit']")" = None ] && [ "$(field "[a['url'] for s in d if s['id'] == '$B_ID' for a in s['addresses']]" < "$T/servers.json" | grep -c "$LOGIN")" = 1 ] && pass "an ssh:// login adds its address to B" || fail "ssh add: $(edit_field error) $(cat "$T/servers.json")"
  debug POST "/rename?window=$WP&kind=server&action=begin" > /dev/null
  panel "$LOGIN" > /dev/null
  echo "$(edit_field error)" | grep -q "already has this address" && pass "an address already saved is refused" || fail "already saved: $(edit_field error)"
  debug POST "/rename?window=$WP&kind=server&action=cancel" > /dev/null
else
  echo "SKIP the panel's ssh:// login: ssh to 127.0.0.1 needs a prompt"
fi

# A little window is recorded as one, never also as a main window that a relaunch would open.
saved_counts() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(len(d.get('windows', [])), len(d.get('littles', [])))" "$T/windows.json" 2>/dev/null; }
SL=$(on "$T/a" "$AL" space new --dir "$T" --name in-a-little-window)
W=$(debug GET /state | field "d['window']")
sleep 1
read -r MAINS _ <<< "$(saved_counts)"
for _ in $(seq 1 50); do debug POST "/little?window=$W&action=open&space=$SL" | grep -q '"error"' || break; sleep 0.2; done
for _ in $(seq 1 50); do [ "$(saved_counts | awk '{print $2}')" = 1 ] && break; sleep 0.2; done
sleep 1
read -r MAINS_AFTER LITTLES_AFTER <<< "$(saved_counts)"
[ "$LITTLES_AFTER" = 1 ] && [ "$MAINS_AFTER" -le "$MAINS" ] && pass "a little window is saved as a little window only ($MAINS_AFTER main, $LITTLES_AFTER little)" || fail "little window saved: $MAINS main before, $MAINS_AFTER main and $LITTLES_AFTER little after"

[ "$FAILS" -eq 0 ] && echo "ALL PASS" || { echo "$FAILS FAILED"; exit 1; }
