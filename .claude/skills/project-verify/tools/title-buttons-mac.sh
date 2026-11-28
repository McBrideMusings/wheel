#!/usr/bin/env bash
# § 4 Title-row buttons in the GPUI Mac app (ADR-0037, ADR-0060): in Orchestrator mode, which keeps the
# earlier row, a machine `[[title.button]]` draws at its end of the row with the state its command
# printed, a `hidden` entry removes the built-in of that id, a press runs the entry's command in the
# space's directory, and a state change moves no neighbour. In Spaces mode no entry is drawn; each
# entry with a command is a command-palette row `title-<id>` titled by its tip, and running it runs the
# command. Reads `GET /geometry` and `.title.row` in /state; the press goes through `POST /title?id=`.
# With WHEEL_SHOTS set it saves the window.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

P1="$SCR/proj1"; mkdir -p "$P1"
start_daemon --state-file "$SCR/spaces.json"
cat >"$INST/wheel.toml" <<'TOML'
[[title.button]]
id = "vpn"
side = "left"
icon = "lock"
tip = "VPN"
command = "echo pressed > pressed.txt"
state = "if [ -f flip ]; then echo '{\"icon\":\"lock.open\",\"tint\":\"red\",\"badge\":\"9\"}'; else echo '{\"icon\":\"lock.fill\",\"tint\":\"green\",\"badge\":\"2\"}'; fi"
every = 1

[[title.button]]
id = "ci"
side = "right"
icon = "checkmark.seal"
tip = "CI"

[[title.button]]
id = "pin"
hidden = true
TOML
w space new "$P1" >/dev/null
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.window_info.windows.windows[0].spaces | length == 1)' 20
geo() { app_get /geometry; }
# Spaces mode draws no entry: each with a command is a palette row, `ci` has none and is an indicator.
check "the palette lists the vpn entry by its tip" poll 10 sh -c "curl -sf -X POST -H 'Authorization: Bearer $(TOKEN)' 'http://127.0.0.1:$DEBUG_PORT/palette?action=open' >/dev/null; curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/state | jq -e '.palette.rows | index(\"action:title-vpn\") != null' >/dev/null"
eq "the palette lists no row for the entry with no command" "$(st '.palette.rows | index("action:title-ci")')" "null"
eq "Spaces mode draws no plugin button" "$(geo | jq -r '.title_buttons | keys | map(select(startswith("plugin-"))) | length')" "0"
app_post "/palette?action=close" >/dev/null
app_post "/mode?mode=orchestrator" >/dev/null
wait_st '.title.mode == "orchestrator"' 6
keys() { geo | jq -r '.title_buttons | keys | join(",")'; }
rect() { geo | jq -c --arg b "$1" '.title_buttons[$b]'; }
chip() { st -c --arg b "$1" '.title.row[] | select(.id == $b) | {icon, tint, badge}'; }
poll 10 sh -c "[ \"\$(curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/geometry | jq -r '.title_buttons | has(\"plugin-vpn\")')\" = true ]"
echo "     vpn: $(chip plugin-vpn)"
eq "the row draws both plugin buttons, no pin, and keeps the other built-ins" "$(keys)" "mode,new-space,palette,plugin-ci,plugin-vpn,processes,queue,session,settings,sidebar"
LEFT="$(geo | jq -r '.title_buttons["plugin-vpn"][0] < .title_buttons["palette"][0]')"
eq "a left plugin sits left of the right-hand group" "$LEFT" "true"
RIGHT="$(geo | jq -r '.title_buttons | .["plugin-ci"][0] < .processes[0]')"
eq "a right plugin sits left of processes, inside the right group" "$RIGHT" "true"
BEFORE="$(geo | jq -c '.title_buttons | with_entries(select(.key != "plugin-vpn"))')"
VPN_BEFORE="$(rect plugin-vpn)"
touch "$P1/flip"
wait_st '[.title.row[] | select(.id == "plugin-vpn" and .badge == "9")] | length == 1' 8
sleep 1
echo "     vpn: $(chip plugin-vpn)"
AFTER="$(geo | jq -c '.title_buttons | with_entries(select(.key != "plugin-vpn"))')"
eq "the state flipped (badge, tint) and no neighbour moved" "$AFTER" "$BEFORE"
eq "...the flipped button keeps its own rect" "$(rect plugin-vpn)" "$VPN_BEFORE"
eq "the flipped button says the new tint and badge" "$(st -c '.title.row[] | select(.id == "plugin-vpn") | [.tint, .badge]')" '["red","9"]'
app_post "/title?id=plugin-vpn" >/dev/null
poll 6 test -s "$P1/pressed.txt"
eq "a press runs the command in the space's directory" "$(cat "$P1/pressed.txt" 2>/dev/null)" "pressed"
if [ -n "${WHEEL_SHOTS:-}" ]; then mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/title-buttons.png" >/dev/null && echo "     shot $WHEEL_SHOTS/title-buttons.png"; fi
finish
