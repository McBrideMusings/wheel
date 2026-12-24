#!/usr/bin/env bash
# § Plugin pages (ADR-0080): a plugin pane whose manifest names a page, in the Mac app.
#
# One space holds a page its backend serves (`served`), a page wheeld serves from the package
# (`folder`), a pane that runs a Luau script (`script`) and a fake agent. The pages are
# plugin-page-fixture.sh's: each reads a stylesheet by relative address, and `served` also reads an
# event stream and posts, then tells its backend what it saw, which the checks read back through
# the agent action the manifest grants. Then: the address without the token is refused, the
# backend's port answers this machine alone and wants wheeld's key, a watched file's save loads the page
# again, a killed backend's page comes back with its next process, a backend that cannot start says
# so in the pane, and a second app attached to this wheeld over its pinned TLS listener, as to a
# remote one, shows the same page.
#
# Needs a built Mac app (mac-lib.sh). WHEEL_SHOTS=<dir> keeps the pictures.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/mac-lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"
RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
# wheeld names the file it serves at debug level.
WHEEL_LOG="info,wheeld::web=debug" start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ"
plugin_pages "$PROJ"
w space new --dir "$PROJ" >/dev/null
export WHEEL_SPACE="$(w space ls | jget spaces.0.id)"
SERVED="$(w space ls | jget spaces.0.root.id)"
FOLDER="$(w pane split "$SERVED" right)"
SCRIPT="$(w pane split "$SERVED" down)"
AGENT="$(w pane split "$FOLDER" down)"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
for p in "$SERVED:served" "$FOLDER:folder" "$SCRIPT:script"; do
  w pane kind "${p%%:*}" plugin --plugin "${p##*:}" --plugin-pane main >/dev/null || fail "pane kind ${p##*:}"
done

at() { echo "$(BASE)/artifacts/$1/web/pages/index.html"; }
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
backend() { w plugin ls --json | jq -r ".. | objects | select(.id? == \"served\") | .backend.$1"; }
shot() { w pane shot "$2" "$SHOTS/$1.png" >/dev/null && echo "     shot $SHOTS/$1.png" || fail "shot $1"; }

# --- the token -----------------------------------------------------------------------------------
eq "3: the page's address without a token is refused" "$(code "$(at "$SERVED")")" "401"
eq "3: and with a wrong one" "$(code -H 'Authorization: Bearer wrong' "$(at "$SERVED")")" "401"
eq "3: so is a post" "$(code -X POST -d '{}' "$(BASE)/artifacts/$SERVED/seen")" "401"
eq "3: and a page served from its folder" "$(code "$(at "$FOLDER")")" "401"
eq "3: another site's page is refused with the token" "$(code -H "Authorization: Bearer $(TOKEN)" -H 'Origin: https://evil.test' "$(at "$SERVED")")" "403"

# --- the Mac app ---------------------------------------------------------------------------------
# Not through `check`, whose subshell would lose the debug port cleanup stops the app by.
launch_app && ok "the hidden app starts" || { fail "the hidden app starts"; finish; }
check "1: the page its backend serves loaded in the app and read its event stream" saw 30 '.seen[-1].ticks' 3
eq "1: the page is at the path the manifest names" "$(seen '.seen[-1].at')" "/artifacts/$SERVED/web/pages/index.html"
eq "1: its relative stylesheet applied" "$(seen '.seen[-1].background')" "rgb(18, 74, 60)"
eq "1: its post came back whole" "$(seen '.seen[-1].posted')" "grün"
eq "1: the backend was told the pane" "$(seen '.seen[-1].about.Pane')" "$SERVED"
eq "1: and the project folder" "$(seen '.seen[-1].about.Project')" "$PROJ"
eq "5: the agent's action reaches the backend that serves the page" "$(seen .pid)" "$(backend pid)"
sleep 1
shot mac-served "$SERVED"
shot mac-folder "$FOLDER"
shot mac-script "$SCRIPT"
check "4: wheeld served the folder's page to the app" grep -Eq "file served.*artifacts $FOLDER/web/pages/index.html.*status=200" "$(LOG)"

# --- the port ------------------------------------------------------------------------------------
BPORT="$(backend port)"
check "the backend's port answers this machine alone" sh -c "lsof -nP -a -p $(backend pid) -iTCP -sTCP:LISTEN | tail -n +2 | grep -v '127.0.0.1:$BPORT ' | wc -l | grep -qx ' *0'"
eq "the backend tells a request that did not come through wheeld by its key" "$(code "http://127.0.0.1:$BPORT/web/pages/index.html")" "403"

# --- loading again -------------------------------------------------------------------------------
N="$(seen '.seen | length')"
OLD="$(backend pid)"
sed -i '' 's/rgb(18, 74, 60)/rgb(120, 60, 20)/' "$PROJ/.wheel/plugins/served/web/look.css"
check "a watched file's save loads the page again" saw 15 '.seen[-1].background' "rgb(120, 60, 20)"
eq "once" "$(seen '.seen | length')" "$((N + 1))"
eq "and the backend keeps running" "$(backend pid)" "$OLD"
kill -9 "$OLD"
restarted() { local p; p="$(backend pid)"; [ "$p" != "$OLD" ] && [ "$p" != null ] && [ -n "$p" ]; }
check "a killed backend starts again" poll 15 restarted
check "and the page loads from the new process with no one asking" saw 20 '.seen[-1].ticks' 3
sleep 1
shot mac-reloaded "$SERVED"

# --- a backend that cannot serve says so ----------------------------------------------------------
sed -i '' 's/^command = .*/command = "echo no such interpreter >\&2; exit 4"/' "$PROJ/.wheel/plugins/served/wheel-plugin.toml"
kill -9 "$(backend pid)"
sleep 3
w pane reload "$SERVED" >/dev/null 2>&1
sleep 2
check "a backend that cannot start is named on the page" sh -c "curl -s -H 'Authorization: Bearer $(TOKEN)' '$(at "$SERVED")' | grep -q 'the backend of plugin served'"
shot mac-refused "$SERVED"
sed -i '' 's/^command = .*/command = "exec python3 backend.py"/' "$PROJ/.wheel/plugins/served/wheel-plugin.toml"
w plugin restart served >/dev/null 2>&1
check "and the page loads by itself once it starts" saw 30 '.seen[-1].ticks' 3

# --- an app attached to this wheeld as to a remote one ---------------------------------------------
kill_app
check "the first app is gone" test -z "$(app_pid)"
FAR_PORT="$PORT" FAR_INST="$INST"
far() { "$WHEEL" --url "ws://127.0.0.1:$FAR_PORT/ws" --token-file "$FAR_INST/token" "$@"; }
FAR_ID="$(far status --json | jq -r .host.id)"
CODE="$(far remote pair --address 127.0.0.1)"
w plugin restart served >/dev/null 2>&1
eq "the backend has served no page since" "$(seen '.seen | length')" "0"
NEAR="$SCR/near"
mkdir -p "$NEAR"
: >"$NEAR/wheel.toml"
NPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
bg "$WHEELD" --usage-fixture "$CHECKS_DIR/no-usage.json" --listen "127.0.0.1:$NPORT" --support-dir "$NEAR" --machine-file "$NEAR/wheel.toml" --log-dir "$NEAR/logs" --cli "$WHEEL" >"$NEAR/out" 2>&1
poll 15 test -s "$NEAR/token"
echo '[]' >"$SCR/servers.json"
PORT="$NPORT" INST="$NEAR" DEBUG_PORT=""
launch_app "WHEEL_GPUI_SERVERS_FILE=$SCR/servers.json" && ok "an app starts on a wheeld of its own" || fail "an app starts on a wheeld of its own"
near_post() { curl -s -X POST -H "Authorization: Bearer $(TOKEN)" --data-binary "${2:-}" "http://127.0.0.1:$DEBUG_PORT$1"; }
near_post "/servers/pair?name=far" "$CODE" >/dev/null
eq "it knows the other wheeld by its pinned TLS address alone" "$(jq -r --arg id "$FAR_ID" '[.[] | select(.id == $id) | .addresses[] | .route] | join(",")' "$SCR/servers.json")" "https"
near_post "/servers/window?server=$FAR_ID" >/dev/null
PORT="$FAR_PORT" INST="$FAR_INST"
check "2: the remote client shows the page, its event stream and its post" saw 30 '.seen[-1].ticks' 3
eq "2: with its stylesheet" "$(seen '.seen[-1].background')" "rgb(120, 60, 20)"
sleep 1
shot mac-remote "$SERVED"

[ "$FAIL" -eq 0 ] || { echo "--- wheeld.log"; grep -E "plugin|artifact" "$(LOG)" | tail -30 | cut -c1-300; }
finish
