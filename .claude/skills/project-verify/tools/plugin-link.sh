#!/usr/bin/env bash
# A plugin pane's Link, Mac: a real click on it opens a browser pane beside the plugin pane (as a link in an
# agent's chat does); with `links.open = os` it goes to the system instead (the hidden app skips the open and
# records it). The app is the bare debug binary, $WHEEL_MAC_BIN (default clients/gpui/target/debug/wheel-gpui).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
BIN="${WHEEL_MAC_BIN:-$REPO/clients/gpui/target/debug/wheel-gpui}"
[ -x "$BIN" ] || { echo "missing $BIN: cargo build --bin wheel-gpui in clients/gpui" >&2; exit 2; }
command -v jq >/dev/null || { echo "needs jq" >&2; exit 2; }
APP_HOME="$SCR/app-home"; mkdir -p "$APP_HOME"
APP_PID=""
trap '[ -z "$APP_PID" ] || kill "$APP_PID" 2>/dev/null; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D/.wheel/plugins/lnk/panes"
touch "$D/wheel.toml"
printf '[plugin]\nid = "lnk"\nversion = "0.1.0"\n\n[[pane]]\nid = "main"\ntitle = "Lnk"\nscript = "panes/main.luau"\n' >"$D/.wheel/plugins/lnk/wheel-plugin.toml"
cat >"$D/.wheel/plugins/lnk/panes/main.luau" <<'LUA'
return {
    init = function() return {} end,
    update = function(state, msg) return state end,
    view = function(state)
        return ui.Column{ ui.Link{ key = "l", title = "Open", destination = "https://example.com/pr/1" }, modifiers = { { frame = { maxWidth = "infinity", maxHeight = "infinity", alignment = "center" } } } }
    end,
}
LUA
w space new --dir "$D" >/dev/null
P="$(w space ls | jget spaces.0.root.id)"
expect_exit 0 "the pane runs the plugin" w pane kind "$P" plugin --plugin lnk --plugin-pane main

DEBUG_PORT="$(pick_port)"
env HOME="$APP_HOME" WHEEL_URL="ws://127.0.0.1:$PORT/ws" WHEEL_TOKEN_FILE="$INST/token" WHEEL_DEBUG_PORT="$DEBUG_PORT" WHEEL_HIDDEN=1 "$BIN" >"$SCR/app.log" 2>&1 &
APP_PID=$!
app_get() { curl -sf -H "Authorization: Bearer $(cat "$INST/token")" "http://127.0.0.1:$DEBUG_PORT$1"; }
app_post() { curl -sf -X POST -H "Authorization: Bearer $(cat "$INST/token")" "http://127.0.0.1:$DEBUG_PORT$1"; }
poll 30 app_get /state
poll 20 sh -c "curl -sf -X POST -H 'Authorization: Bearer $(cat "$INST/token")' 'http://127.0.0.1:$DEBUG_PORT/plugin?pane=$P&action=state' | grep -q Open"

click() { app_post "/pane/click?pane=$P" >/dev/null; }
click
check "a click on the Link opens a browser pane beside the plugin pane" poll 10 sh -c "[ \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file $INST/token pane ls | grep -c browser)\" -ge 1 ]"
echo "last_link: $(app_get /state | jq -c .last_link)"
w pane ls

S="$(w space ls | jget spaces.0.id)"
w config set links.open os --space "$S" >/dev/null
click
os_link() { [ "$(app_get /state | jq -r '.last_link.opened + ":" + (.last_link.os|tostring)')" = "system:true" ]; }
check "with links.open = os the Link goes to the system" poll 10 os_link
echo "last_link: $(app_get /state | jq -c .last_link)"
finish
