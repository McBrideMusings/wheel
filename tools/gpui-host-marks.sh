#!/bin/bash
# The sidebar heading's link mark in the hidden GPUI app. A is the app's local wheeld. B runs from a
# deploy's folder shape (root/current, root/staged) and is reached as ssh://127.0.0.1, so it has a
# version waiting; C is a paired address nothing answers on. Needs ssh to this Mac with no prompt.
# SHOTS=<dir> draws the window in each state.
# It touches no login Keychain item: the app runs under a scratch HOME, where it keeps credentials
# in a file, and each wheeld reads usage from a fixture, so it never asks for a Claude login.
#   tools/gpui-host-marks.sh [path to Wheel Dev.app]   # after `clients/gpui/tools/build.py dev`
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=$ROOT/target/debug/wheeld
WHEEL=$ROOT/target/debug/wheel
T=/private/tmp/claude/wheel/gpui-host-marks
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
}
trap cleanup EXIT
start() { # <dir> <wheeld> <local port> [remote port]
  mkdir -p "$1/support" "$1/logs"
  # Named for the pictures: the app's own wheeld reads mac, the paired one dev.
  local name=mac
  [ -n "${4:-}" ] && name=dev
  printf '[server]\nname = "%s"\n' "$name" > "$1/machine.toml"
  [ -n "${4:-}" ] && printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$4" >> "$1/machine.toml"
  "$2" --usage-fixture "$T/usage.json" --listen "127.0.0.1:$3" --support-dir "$1/support" --machine-file "$1/machine.toml" --log-dir "$1/logs" --cli "$WHEEL" >> "$1/wheeld.out" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 1 100); do [ -f "$1/support/token" ] && nc -z 127.0.0.1 "$3" > /dev/null 2>&1 && return; sleep 0.2; done
  echo "wheeld in $1 never listened"
}
on() { local d=$1 p=$2; shift 2; env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$p/ws" --token-file "$d/support/token" "$@"; }
debug() { curl -s -X "$1" -H "Authorization: Bearer $(cat "$T/a/support/token")" ${3:+--data-binary "$3"} "http://127.0.0.1:$DEBUG$2"; }
mark() { debug GET /state | python3 -c 'import json,sys; print(next((h["mark"] for h in json.load(sys.stdin).get("directory", []) if h["server"] == sys.argv[1]), "no such host"))' "$1"; }
await_mark() { # <server> <mark> <what>
  local got
  for _ in $(seq 1 150); do got=$(mark "$1"); [ "$got" = "$2" ] && { pass "$3"; return; }; sleep 0.2; done
  fail "$3: mark is $got"
}
shot() { [ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && debug POST "/window/snapshot?path=$SHOTS/$1.png" > /dev/null; }

# Under a scratch HOME a Keychain call puts "Keychain Not Found" on the screen; an app built before
# servers.rs kept credentials in a file there is never launched.
grep -qa wheel-gpui-server-credentials.json "$APP/Contents/MacOS/Wheel" || { echo "refusing to launch $APP: built before the scratch-HOME credential file" >&2; exit 2; }
rm -rf "$T"
APP_HOME="$T/home"
CREDS="$APP_HOME/Library/Application Support/wheel-gpui/wheel-gpui-server-credentials.json"
mkdir -p "$T/b/root/current" "$APP_HOME"
echo '{"accounts": []}' > "$T/usage.json"
cp "$WHEELD" "$T/b/root/current/wheeld"
cp "$(dirname "$WHEELD")/wheeld-tty" "$T/b/root/current/"
ln -s "versions/newer-0" "$T/b/root/staged"
AL=$(port); BL=$(port); BR=$(port); DEBUG=$(port)
start "$T/a" "$WHEELD" "$AL"
start "$T/b" "$T/b/root/current/wheeld" "$BL" "$BR"
B_PID=${PIDS[1]}
B_ID=$(on "$T/b" "$BL" status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["host"]["id"])')
on "$T/a" "$AL" space new --dir "$T" --name on-a > /dev/null
on "$T/b" "$BL" space new --dir "$T" --name on-b > /dev/null
HOME="$APP_HOME" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" \
  WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows.json" \
  "$APP/Contents/MacOS/Wheel" > "$T/app.out" 2>&1 &
APP_PID=$!
PIDS+=($APP_PID)
for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done
debug POST "/sidebar?open=true" > /dev/null
debug POST "/servers/pair?name=marks-check" "$(on "$T/b" "$BL" remote pair --address 127.0.0.1)" > /dev/null
await_mark local None "this Mac's wheeld, connected and current, has no mark"

# The same host again over ssh, the one route a client restarts a server on, and a silent one.
kill "$APP_PID"; wait "$APP_PID" 2>/dev/null
python3 - "$T/servers.json" <<'PY'
import copy, json, os, sys
path = sys.argv[1]
servers = json.load(open(path))
b = servers[0]
silent = copy.deepcopy(b)
silent.update(id="c-silent", label="agent")
# TEST-NET-1: packets go nowhere, so a try lasts until it times out.
silent["addresses"] = [dict(b["addresses"][0], url="wss://192.0.2.1:7430/ws")]
silent.pop("answered", None)
b["addresses"] = [{"route": "ssh", "url": "ssh://%s@127.0.0.1" % os.environ["USER"]}]
b.pop("answered", None)
json.dump(servers + [silent], open(path, "w"), indent=2)
PY
python3 -c 'import json,sys; p=sys.argv[1]; c=json.load(open(p)); c["c-silent"]="unused"; json.dump(c, open(p,"w"))' "$CREDS" || fail "pairing kept no credential file under the scratch HOME"
# The far end of the ssh route is B, not whatever wheel this account's PATH finds.
WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$T/b/support/token'" HOME="$APP_HOME" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" \
  WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows.json" \
  "$APP/Contents/MacOS/Wheel" > "$T/app2.out" 2>&1 &
APP_PID=$!
PIDS+=($APP_PID)
for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done
debug POST "/sidebar?open=true" > /dev/null
await_mark c-silent "Connecting…" "the first try to a silent host reads Connecting"
await_mark "$B_ID" "Restart to Update" "a host with a staged version offers the update"
shot connecting-and-update
await_mark c-silent "Not connected" "once that try fails the host reads Not connected"
shot not-connected
debug POST "/sidebarpress?id=update&host=$B_ID" > /dev/null
for _ in $(seq 1 50); do grep -q "Restart Server for window .* refused\|asked to run its staged version" "$T/app2.out" && break; sleep 0.2; done
grep -q "asked to run its staged version" "$T/app2.out" && pass "pressing the mark sends server_update" || fail "no server_update in the app's output"
await_mark "$B_ID" "Restart to Update" "a refused update leaves the offer"
# Gone without a word, as a machine that slept: a wheeld told to stop says so and reads Restarting.
kill -9 "$B_PID"
await_mark "$B_ID" "Not connected" "a host whose wheeld is gone reads Not connected"
shot host-gone
debug POST "/sidebarpress?id=retry&host=$B_ID" > /dev/null
for _ in $(seq 1 100); do debug GET /state | grep -q "Could not connect to dev" && break; sleep 0.2; done
debug GET /state | grep -q "Could not connect to dev" && pass "a retry that fails posts why" || fail "no toast after the retry"
await_mark "$B_ID" "Not connected" "the mark is back after a failed retry"
shot retry-failed
# A silent host takes until the deadline to fail, so the arc a press starts can be read.
debug POST "/sidebarpress?id=retry&host=c-silent" > /dev/null
await_mark c-silent "Connecting…" "pressing not connected shows the arc"
await_mark c-silent "Not connected" "and the mark returns when that try fails"
# Back again, then told to stop: the heading turns while it restarts.
start "$T/b" "$T/b/root/current/wheeld" "$BL" "$BR"
B_PID=${PIDS[${#PIDS[@]} - 1]}
debug POST "/sidebarpress?id=retry&host=$B_ID" > /dev/null
await_mark "$B_ID" "Restart to Update" "a retry of a host that is back connects"
kill "$B_PID"
await_mark "$B_ID" "Restarting…" "a wheeld told to stop reads Restarting"
shot restarting
grep -rq "usage logins found" "$T/a/logs" "$T/b/logs" && fail "a wheeld read the Claude logins" || pass "neither wheeld read a Claude login"
echo "$FAILS failed"
[ "$FAILS" = 0 ]
