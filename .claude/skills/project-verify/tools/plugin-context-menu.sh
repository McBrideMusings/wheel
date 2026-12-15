#!/usr/bin/env bash
# A plugin's `contextMenu`, Mac: the hidden app opens a view's menu through the debug server, lists its
# items, picks a message item (the script hears it) and a `reveal` item (logged, nothing opens). No copy
# item is picked: the app writes the person's own clipboard. A real right-click is checked by hand.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D/.wheel/plugins/menu/panes"
touch "$D/wheel.toml" "$D/shown.txt"
printf '[plugin]\nid = "menu"\nversion = "0.1.0"\n\n[[pane]]\nid = "main"\ntitle = "Menu"\nscript = "panes/main.luau"\n' >"$D/.wheel/plugins/menu/wheel-plugin.toml"
cat >"$D/.wheel/plugins/menu/panes/main.luau" <<EOF
return {
    init = function() return { said = "nothing" } end,
    update = function(state, msg) if msg.type == "say" then state.said = "hello" end return state end,
    view = function(state)
        return ui.Column{ ui.Text{ key = "t", text = "said " .. state.said, modifiers = { { contextMenu = {
            { label = "Say hello", action = { type = "say" } },
            { divider = true },
            { label = "More", menu = { { label = "Show in Finder", action = { reveal = { url = "file://$D/shown.txt" } } } } },
        } } } } }
    end,
}
EOF
w space new --dir "$D" >/dev/null
P="$(w space ls | jget spaces.0.root.id)"
expect_exit 0 "the pane runs the plugin" w pane kind "$P" plugin --plugin menu --plugin-pane main

launch_app
wait_st --arg p "$P" 'tostring | contains("said nothing")' 20
MENU="$(app_post "/plugin?pane=$P&action=menu&component=root/%3Dt")"
check "the menu opens with the page's items" "$(echo "$MENU" | jq -r '.menu | tostring | contains("Say hello") and contains("Show in Finder")')" true
check "a picked message item reaches the script" "$(app_post "/plugin?pane=$P&action=menu_pick&value=0" >/dev/null; sleep 0.5; app_get "/plugin?pane=$P&action=state" >/dev/null; app_post "/plugin?pane=$P&action=state" | jq -r 'tostring | contains("said hello")')" true
app_post "/plugin?pane=$P&action=menu&component=root/%3Dt" >/dev/null
app_post "/plugin?pane=$P&action=menu_pick&value=1" >/dev/null
sleep 1
check "a picked reveal item asks for Finder" "$(st 'tostring | contains("plugin reveal")')" true
finish
