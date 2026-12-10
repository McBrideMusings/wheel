#!/usr/bin/env bash
# § 8 The Mac app logs connections, requests and transcripts itself and pushes them to Loki with
# no wheeld in between. Runs the GPUI binary hidden (never shown, never key) against this script's
# own daemon with LOGSHIP_ENDPOINT, LOGSHIP_APP=wheel-e2e and a unique device label, then reads
# its lines back through logcli: the handshake with its compat level, a request with op, pane,
# ok and ms, the empty prompt an agent pane drew with the state the client held, the link closing
# with its reason when the daemon stops, the reconnect that follows, and a start with no wheeld
# running at all. A request of an op wheeld calls traffic (`quiet_ops` in its `status`) that
# worked leaves no line and one that failed does. No typed text may be in any of them.
#
# Needs a built clients/gpui binary (cargo build -p wheel-gpui, or $WHEEL_GPUI_BIN), the endpoint
# in WHEEL_LOGSHIP_ENDPOINT (~/.claude/.env), LOKI_ADDR and logcli.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
GPUI="${WHEEL_GPUI_BIN:-$REPO/clients/gpui/target/debug/wheel-gpui}"
APP_PID=""
app_stop() { [ -z "$APP_PID" ] || { kill "$APP_PID" 2>/dev/null; wait "$APP_PID" 2>/dev/null; APP_PID=""; }; }
trap 'app_stop; cleanup' EXIT

[ -x "$GPUI" ] || { echo "missing $GPUI: cargo build -p wheel-gpui in clients/gpui" >&2; exit 2; }
[ -n "${WHEEL_LOGSHIP_ENDPOINT:-}" ] && [ -n "${LOKI_ADDR:-}" ] || { echo "set WHEEL_LOGSHIP_ENDPOINT and LOKI_ADDR (~/.claude/.env)" >&2; exit 2; }

DEVICE="e2e-$$-$RANDOM"
APP_HOME="$SCR/app-home"; mkdir -p "$APP_HOME"
DEBUG_PORT="$(pick_port)"

# launch: the app on this script's daemon (or none: $1 = nodaemon points it at a closed port).
launch() {
  local url="ws://127.0.0.1:$PORT/ws"
  [ "${1:-}" = nodaemon ] && url="ws://127.0.0.1:$(pick_port)/ws"
  HOME="$APP_HOME" WHEEL_URL="$url" WHEEL_TOKEN_FILE="$INST/token" WHEEL_DEBUG_PORT="$DEBUG_PORT" WHEEL_HIDDEN=1 \
    LOGSHIP_ENDPOINT="$WHEEL_LOGSHIP_ENDPOINT" LOGSHIP_APP=wheel-e2e LOGSHIP_DEVICE="$DEVICE" WHEEL_APPLOG_DIR="$SCR/applog" \
    "$GPUI" --hidden >>"$SCR/app.out" 2>&1 &
  APP_PID=$!
}
app_get() { curl -sf -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT$1"; }
app_post() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT$1"; }
st() { app_get /state | jq -r "$@"; }
wait_st() {
  local i secs=10
  if [ $# -gt 1 ] && [[ "${!#}" =~ ^[0-9]+$ ]]; then secs="${!#}"; set -- "${@:1:$#-1}"; fi
  for i in $(seq 1 $((secs * 10))); do [ "$(st "$@" 2>/dev/null)" = true ] && return 0; sleep 0.1; done
  return 1
}

# in_loki <regex> <seconds>: a line of this run's device matching the regex reached Loki.
LINES="$SCR/loki.txt"
in_loki() {
  logcli query --quiet --since=30m --limit=5000 --forward --output=raw "{app=\"wheel-e2e\", device=\"$DEVICE\"}" 2>/dev/null >"$LINES" || true
  grep -Eq -- "$1" "$LINES"
}
# Deadline-based: each logcli call takes seconds, so poll's 100 ms count would run for many minutes.
loki() { local end=$((SECONDS + ${2:-45})); while [ "$SECONDS" -lt "$end" ]; do in_loki "$1" && return 0; sleep 2; done; return 1; }

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
S="$(w space new --dir "$SCR/a")"
P="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node? == "pane") | .id][0]')"

launch
check "the app connects" wait_st '.connection == "connected"' 30
w pane start "$P" agent >/dev/null

# A quiet op's request that worked is not logged, one that failed is: space_procs is on wheeld's
# list, answered for a space that exists and refused for one that does not.
quiet_listed() { w status --json | jq -e '.quiet_ops | index("space_procs")' >/dev/null; }
check "wheeld sends its quiet ops in status" quiet_listed
check "the app asks wheeld for a space's processes" app_post "/procs?action=list&space=$S"
check "the app asks for a space that is not there" app_post "/procs?action=list&space=s0nope"
check "wheeld answered the one that worked" bash -c 'for i in $(seq 1 50); do grep -q "space procs.*$1" "$0" && exit 0; sleep 0.2; done; exit 1' "$(LOG)" "$S"
check "a failed request of a quiet op reaches Loki" loki 'request server=local op=space_procs pane=s0nope ok=false'
check "a request of a quiet op that worked does not" bash -c '! grep -E "op=space_procs pane=$1 ok=true" "$0"' "$LINES" "$S"

check "the handshake reaches Loki with the compat level" loki 'handshake server=local up: compat=[0-9]+ protocol=[0-9]+'
check "a request line has op, pane, ok and ms" loki 'request server=local op=[a-z_]+ pane=[^ ]+ ok=true ms=[0-9]+'
check "the empty agent pane says what the client held" loki 'transcript .* in pane '"$P"': empty prompt drawn, state=[a-z_]+ attaches=[0-9]+ context='
check "an attach says how many events it carried" loki 'transcript .*: replaced by an attach, [0-9]+ events in'
stop_daemon
check "the link closing reaches Loki with its reason" loki 'link server=local (closed|not opened) after [0-9]+ failed tries: '
check "the reconnect and its back-off reach Loki" loki 'reconnect server=local try=[0-9]+ wait_ms=[0-9]+'
start_daemon --state-file "$SCR/spaces.json"
check "the app reconnects" wait_st '.connection == "connected"' 30
app_stop

launch nodaemon
check "an app attached to no wheeld still logs why" loki 'dial server=local|link server=local not opened'
app_stop

in_loki . >/dev/null; check "no request line carries a field beyond op, pane, ok, err and ms" bash -c '! grep "request server=" "$0" | grep -Ev "^\[net\] request server=[^ ]+ op=[a-z_]+ pane=[^ ]+ (sent|ok=(true|false)( err=[^ ]*)?) ms=[0-9]+$"' "$LINES"
finish
