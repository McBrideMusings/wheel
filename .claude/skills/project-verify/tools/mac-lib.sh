#!/usr/bin/env bash
# Helpers for the checks that drive the Mac app through its debug server. Source it after lib.sh
# and after start_daemon; never run it.
#
# The app is the GPUI client's bundle in $WHEEL_MAC_APP (default the one
# `python3 clients/gpui/tools/build.py` makes), run hidden against this script's own daemon, with
# its own debug port and HOME, so the person's running Wheel and the files the app keeps under
# ~/Library/Application Support/wheel-gpui (crash marks, servers.json) are never touched. A hidden
# app saves no windows, so nothing it shows survives a relaunch. Needs jq.

command -v jq >/dev/null || { echo "the Mac checks need jq" >&2; exit 2; }
APP="${WHEEL_MAC_APP:-$REPO/clients/gpui/target/app/Wheel.app}"
[ -d "$APP" ] || { echo "missing $APP: run python3 clients/gpui/tools/build.py first" >&2; exit 2; }
APP_BIN="$APP/Contents/MacOS/Wheel"
DEBUG_PORT=""
APP_HOME="$SCR/app-home"
mkdir -p "$APP_HOME"

# The app's PID: whoever listens on its debug port.
app_pid() { [ -n "$DEBUG_PORT" ] && lsof -nP -iTCP:"$DEBUG_PORT" -sTCP:LISTEN -t 2>/dev/null | head -1; }

# launch_app [VAR=value ...]: start the app in the background, without taking focus, and wait for its debug server.
launch_app() {
  # Under this scratch HOME a Keychain call puts "Keychain Not Found" on the person's screen; an
  # app built before servers.rs kept credentials in a file here (CREDENTIAL_FILE) never launches.
  grep -qa wheel-gpui-server-credentials.json "$APP_BIN" || { echo "refusing to launch $APP: built before the scratch-HOME credential file; rebuild with python3 clients/gpui/tools/build.py" >&2; exit 2; }
  [ -n "$DEBUG_PORT" ] || DEBUG_PORT="$(pick_port)"
  local extra=() v
  for v in "$@"; do extra+=(--env "$v"); done
  open -g -n \
    --env "WHEEL_URL=ws://127.0.0.1:$PORT/ws" \
    --env "WHEEL_TOKEN_FILE=$INST/token" \
    --env "WHEEL_DEBUG_PORT=$DEBUG_PORT" \
    --env "WHEEL_HIDDEN=1" \
    --env "HOME=$APP_HOME" \
    "${extra[@]}" "$APP"
  poll 30 app_get /state
}

# app_get <path>: the debug server's reply, with the daemon's token as the debug server wants it.
app_get() { curl -sf -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT$1"; }
app_post() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT$1"; }
# app_key <chord>: press a chord such as cmd+s (a bare + in a query string is a space).
app_key() { app_post "/key?keys=$(printf %s "$1" | sed 's/+/%2B/g')"; }
# st [jq options] <filter>: a value from the app's /state.
st() { app_get /state | jq -r "$@"; }

# wait_st [jq options] <jq boolean expression> [seconds]: wait until /state satisfies the expression.
wait_st() {
  local i secs=10
  if [ $# -gt 1 ] && [[ "${!#}" =~ ^[0-9]+$ ]]; then secs="${!#}"; set -- "${@:1:$#-1}"; fi
  for i in $(seq 1 $((secs * 10))); do
    [ "$(st "$@" 2>/dev/null)" = true ] && return 0
    sleep 0.1
  done
  return 1
}

# kill_app: stop the app by PID, as the cleanup does.
kill_app() {
  local p; p="$(app_pid)"
  [ -z "$p" ] || { kill "$p" 2>/dev/null; poll 10 sh -c "! kill -0 $p 2>/dev/null"; }
}

# mkspaces <n>: n project directories as spaces, printing their ids on stdout, one per line.
mkspaces() {
  local i d
  for i in $(seq 1 "$1"); do
    d="$SCR/proj$i"; mkdir -p "$d"
    w space new --dir "$d"
  done
}

# The app's windows are .window_info.windows.windows in /state, the background spaces
# .window_info.windows.background (the `wheel window ls` reply).
# win_ids: every window's id, in the app's order.
win_ids() { st '.window_info.windows.windows[].id'; }
# win_of <space>: the id of the window listing the space, or nothing.
win_of() { st --arg s "$1" '.window_info.windows.windows[] | select(any(.spaces[]; .id == $s)) | .id' 2>/dev/null; }

app_cleanup() { kill_app; true; }
