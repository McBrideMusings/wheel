#!/usr/bin/env bash
# wheel-dn8y4.1: the Mac's agent list holds every agent on every connected wheeld, needing-you
# first, each row naming its machine. Two throwaway wheelds: A, the hidden app's own, and B, a
# "remote" host reached over ssh://127.0.0.1 (this Mac's sshd and the person's keys; the far end's
# `wheel` is pointed at B). A runs one idle fake agent; B runs one idle fake agent and one asked
# "permission", which waits on the person. The app's /state `agent_list` must list all three with
# B's waiting agent first, named for B, and the count of waiting rows must be 1.
# Exits 0 with SKIP when ssh to 127.0.0.1 needs a prompt. Prints PASS or
# FAIL per check; kills what it starts by pid.
#
#   .claude/skills/project-verify/tools/agent-list.sh [path to Wheel.app]
#   # default clients/gpui/target/app/Wheel.app; run after `python3 clients/gpui/tools/build.py release`
#   # and `cargo build -p wheeld -p wheel-cli`
NO_USAGE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/no-usage.json"
set -u
ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
APP=${1:-$ROOT/clients/gpui/target/app/Wheel.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
T=${AGENT_LIST_DIR:-/private/tmp/claude/wheel/agent-list}
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  sleep 0.5
  for p in "${PIDS[@]}"; do kill -9 "$p" 2>/dev/null; done
}
trap cleanup EXIT

# start <dir> <local port> [remote port]: a wheeld whose claude is the fake agent.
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
debug() { curl -s -X "$1" -H "Authorization: Bearer $(cat "$T/a/support/token")" "http://127.0.0.1:$DEBUG$2"; }
# list <jq filter>: a value from the app's agent_list.
list() { debug GET /state | jq -c "$1"; }
# until_list <seconds> <jq boolean over agent_list>: waits for it; prints the last list.
until_list() {
  local v=""
  for _ in $(seq 1 $(($1 * 5))); do
    [ "$(list ".agent_list | $2" 2>/dev/null)" = true ] && return 0
    sleep 0.2
  done
  return 1
}
# agent_in <dir> <port> <space>: start a fake claude in the space's first pane; prints the pane id.
agent_in() {
  local pane
  pane=$(on "$1" "$2" pane ls | awk -v s="$3" '$1 == s {print $2; exit}')
  on "$1" "$2" pane start "$pane" agent --agent claude > /dev/null 2>&1
  echo "$pane"
}

[ -x "$APP/Contents/MacOS/Wheel" ] || { echo "FAIL no app at $APP: run python3 clients/gpui/tools/build.py release"; exit 1; }
if ! ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true > /dev/null 2>&1; then
  echo "SKIP: ssh to 127.0.0.1 needs a prompt"
  exit 0
fi
rm -rf "$T"
mkdir -p "$T/pa" "$T/pb1" "$T/pb2" "$T/bhome"
AL=$(port); BL=$(port); BR=$(port); DEBUG=$(port)
start "$T/a" "$AL"
HOME="$T/bhome" start "$T/b" "$BL" "$BR"
B_ID=$(on "$T/b" "$BL" status --json | jq -r '.host.id')
SA=$(on "$T/a" "$AL" space new --dir "$T/pa" --name on-a)
SB1=$(on "$T/b" "$BL" space new --dir "$T/pb1" --name on-b-idle)
SB2=$(on "$T/b" "$BL" space new --dir "$T/pb2" --name on-b-asks)
PA=$(agent_in "$T/a" "$AL" "$SA")
PB1=$(agent_in "$T/b" "$BL" "$SB1")
PB2=$(agent_in "$T/b" "$BL" "$SB2")
on "$T/b" "$BL" pane rename "$PB2" "Asks first" > /dev/null

printf '[{"id": "%s", "label": "viassh", "addresses": [{"route": "ssh", "url": "ssh://127.0.0.1"}], "enabled": true}]' "$B_ID" > "$T/servers.json"
WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$T/b/support/token'" \
  WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$AL/ws" WHEEL_TOKEN_FILE="$T/a/support/token" \
  WHEEL_GPUI_SERVERS_FILE="$T/servers.json" WHEEL_GPUI_WINDOWS_FILE="$T/windows.json" HOME="$T/apphome" \
  "$APP/Contents/MacOS/Wheel" --space "$SA" > "$T/app.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do debug GET /state > /dev/null 2>&1 && break; sleep 0.2; done

until_list 30 'length == 3' && pass "the list holds the three agents of both servers" || fail "agent_list never held 3 rows: $(list .agent_list)"
eq_list() { [ "$(list "$2")" = "$3" ] && pass "$1" || fail "$1: got $(list "$2"), wanted $3"; }
eq_list "each row names its server" '[.agent_list[] | [.pane, .server]] | sort' "$(jq -cn --arg a "$PA" --arg b1 "$PB1" --arg b2 "$PB2" --arg bid "$B_ID" '[[$a, "local"], [$b1, $bid], [$b2, $bid]] | sort')"
eq_list "no row waits before the request" '[.agent_list[] | select(.needs_you)] | length' 0

AGB2=$(on "$T/b" "$BL" status --json | jq -r --arg p "$PB2" '[.. | objects | select(.id? == $p and .agent?) | .agent][0]')
on "$T/b" "$BL" agent send "$AGB2" permission > "$T/send.out" 2>&1 &
PIDS+=($!)
until_list 20 '.[0].needs_you' && pass "the waiting agent on B sorts first" || fail "B's waiting agent never sorted first: $(list .agent_list)"
eq_list "the first row is B's renamed pane" '.agent_list[0] | [.pane, .server, .label, .status]' "$(jq -cn --arg p "$PB2" --arg bid "$B_ID" '[$p, $bid, "Asks first", "needs_you"]')"
eq_list "exactly one row waits" '[.agent_list[] | select(.needs_you)] | length' 1
eq_list "B's rows carry B's name" '[.agent_list[] | select(.server != "local") | .server_name] | unique | length' 1

# wheel-dn8y5: the Agents button is the only place the list shows, and its menu is the list. With the
# sidebar open the button sits in the sidebar's top row (the window's title row holds none); with
# it closed the button sits in the title row. Pressing it opens the same menu either way.
side() { debug GET /state | jq -c "$1"; }
debug POST "/sidebar?open=true" > /dev/null
sleep 1
[ "$(side '.sidebar.shown')" = true ] && pass "the sidebar is open" || fail "the sidebar did not open"
[ "$(side '.sidebar.top.agents | length')" = 4 ] && pass "the open sidebar's top row holds the Agents button" || fail "no Agents button in the sidebar's top row: $(side .sidebar.top)"
[ "$(side '.title.row | map(.id) | index("agents")')" = null ] && pass "the title row holds no Agents button while the sidebar is open" || fail "title row has an Agents button with the sidebar open: $(side .title.row)"
debug POST "/titlemenu?action=open&menu=agents" > /dev/null
sleep 1
cards='[.title.menu.rows[] | select(.heading | not)]'
[ "$(side "$cards | length")" = 3 ] && pass "the Agents menu holds a card per agent" || fail "Agents menu rows: $(side .title.menu)"
[ "$(side '[.title.menu.rows[] | select(.heading) | .title]')" = '["Needs you","Idle"]' ] && pass "the cards sit under a heading per state" || fail "headings: $(side .title.menu)"
[ "$(side "$cards | .[0].title")" = '"Asks first"' ] && pass "the waiting agent is the first card" || fail "first card: $(side "$cards | .[0]")"
[ "$(side "$cards | .[0].detail")" = '"on-b-asks · viassh"' ] && pass "a card reads its space and machine" || fail "first card's subtitle: $(side "$cards | .[0].detail")"
debug POST "/window/snapshot?path=$T/sidebar-agents.png" > /dev/null && echo "shot: $T/sidebar-agents.png"
debug POST "/titlemenu?action=close" > /dev/null
debug POST "/sidebar?open=false" > /dev/null
sleep 1
eq_list "the closed sidebar's title row holds the Agents button badged with the waiting count" '.title.row[] | select(.id == "agents") | .badge' '"1"'
debug POST "/titlemenu?action=open&menu=agents" > /dev/null
sleep 1
[ "$(side '[.title.menu.rows[] | select(.heading | not)] | length')" = 3 ] && pass "the closed sidebar's Agents menu lists the three agents" || fail "Agents menu rows: $(side .title.menu)"
debug POST "/window/snapshot?path=$T/title-agents.png" > /dev/null && echo "shot: $T/title-agents.png"

# A working agent's card carries its last message, one whose space the window never drew included.
debug POST "/titlemenu?action=close" > /dev/null
AGA=$(on "$T/a" "$AL" status --json | jq -r --arg p "$PA" '[.. | objects | select(.id? == $p and .agent?) | .agent][0]')
on "$T/a" "$AL" agent send "$AGA" "hello" > "$T/hello.out" 2>&1
sleep 3
on "$T/a" "$AL" agent send "$AGA" "work slowly 90" > "$T/slow.out" 2>&1 &
PIDS+=($!)
mkdir -p "$T/pa2"
SA2=$(on "$T/a" "$AL" space new --dir "$T/pa2" --name on-a-undrawn)
PA2=$(agent_in "$T/a" "$AL" "$SA2")
AGA2=$(on "$T/a" "$AL" status --json | jq -r --arg p "$PA2" '[.. | objects | select(.id? == $p and .agent?) | .agent][0]')
on "$T/a" "$AL" agent send "$AGA2" "hello" > "$T/hello2.out" 2>&1
sleep 3
on "$T/a" "$AL" agent send "$AGA2" "work slowly 90" > "$T/slow2.out" 2>&1 &
PIDS+=($!)
sleep 3
debug POST "/titlemenu?action=open&menu=agents" > /dev/null
sleep 0.05
[ "$(side '.title.menu.moving')" = true ] && pass "the list is easing in just after it opens" || fail "the list was not moving as it opened: $(side .title.menu.moving)"
sleep 1
# The list keeps asking for frames while a card's words shimmer, so at rest it moves exactly when a card shimmers.
[ "$(side '.title.menu.moving == ([.title.menu.rows[] | select(.note_phase != null)] | length > 0)')" = true ] && pass "a second after it opened the list moves only for the shimmering words" || fail "the list's motion a second after it opened: $(side '.title.menu.moving')"
[ "$(side '[.title.menu.rows[] | select(.card_mark == "WorkingDots")] | length')" = 2 ] && pass "each working card carries the three dots" || fail "marks: $(side '[.title.menu.rows[] | .card_mark]')"
[ "$(side '[.title.menu.rows[] | select(.card_mark == "Request")] | length')" = 1 ] && pass "the waiting card carries the request mark" || fail "request marks: $(side '[.title.menu.rows[] | .card_mark]')"
[ "$(side '[.title.menu.rows[] | select(.card_mark == "None")] | length')" = 1 ] && pass "the idle card carries no mark" || fail "idle marks: $(side '[.title.menu.rows[] | .card_mark]')"
[ "$(side '[.title.menu.rows[] | select(.heading) | .title] | index("Working") != null')" = true ] && pass "a working agent sits under Working" || fail "headings: $(side .title.menu)"
[ "$(side '[.title.menu.rows[] | select(.note)] | length')" = 2 ] && pass "both working cards carry their last message, the undrawn space's too" || fail "notes: $(side .title.menu.rows)"
[ "$(side '[.title.menu.rows[] | select(.note_phase == "Tool(Run)")] | length')" = 2 ] && pass "a card whose agent runs a call carries that kind of work, so its words shimmer in the call's colour" || fail "note phases: $(side '[.title.menu.rows[] | .note_phase]')"
debug POST "/window/snapshot?path=$T/agents-working.png" > /dev/null && echo "shot: $T/agents-working.png"

echo "$FAILS failed"
exit "$FAILS"
