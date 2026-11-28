#!/usr/bin/env bash
# § 4 Window mode in the Mac app: a window's mode is its own and changes with the debug call and with
# the bound keys; the Spaces and Agents row (ADR-0060) has no mode button, so the eye is the only
# control that changes with the mode and no control moves; Orchestrator mode keeps the earlier row, whose
# mode button is a 28 pt slot between the session menu and the processes button, and
# `[[title.button]] id = "mode" hidden = true` removes it there. With WHEEL_SHOTS set it saves the
# window in each mode.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

P1="$SCR/proj1"; mkdir -p "$P1"
start_daemon --state-file "$SCR/spaces.json"
w space new "$P1" >/dev/null
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.[0].spaces | length == 1)' 20
w_mode() { st '.title.mode'; }
rects() { app_get /geometry | jq -c '.title_buttons'; }
others() { rects; }
eq "a new window shows spaces" "$(w_mode)" "spaces"
eq "the Spaces row has no mode button" "$(rects | jq -r 'has("mode")')" "false"
BEFORE="$(others)"
if [ -n "${WHEEL_SHOTS:-}" ]; then mkdir -p "$WHEEL_SHOTS"; app_post "/window/snapshot?path=$WHEEL_SHOTS/mode-spaces.png" >/dev/null && echo "     shot $WHEEL_SHOTS/mode-spaces.png"; fi
app_post "/mode?mode=agents" >/dev/null
wait_st '.title.mode == "agents"' 6
eq "the debug call sets the window's mode to agents" "$(w_mode)" "agents"
eq "no other title-row button moved" "$(others)" "$BEFORE"
eq "the eye draws active in Agents mode" "$(st -c '.title.row[] | select(.id == "eye") | .active')" "true"
if [ -n "${WHEEL_SHOTS:-}" ]; then app_post "/window/snapshot?path=$WHEEL_SHOTS/mode-agents.png" >/dev/null && echo "     shot $WHEEL_SHOTS/mode-agents.png"; fi
app_post "/key?keys=opt%2Bcmd%2B1" >/dev/null
wait_st '.title.mode == "spaces"' 6
eq "opt+cmd+1 returns to spaces" "$(w_mode)" "spaces"
app_post "/key?keys=opt%2Bcmd%2B2" >/dev/null
wait_st '.title.mode == "agents"' 6
eq "opt+cmd+2 shows Agents" "$(w_mode)" "agents"
LOG="$(st '.log[]')"
check "the app log records both changes" sh -c "grep -q ': mode agents' <<<\"\$1\" && grep -q ': mode spaces' <<<\"\$1\"" _ "$LOG"
app_post "/mode?mode=orchestrator" >/dev/null
wait_st '.title.mode == "orchestrator"' 6
check "Orchestrator mode draws the mode button" poll 10 sh -c "[ \"\$(curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/geometry | jq -r '.title_buttons | has(\"mode\")')\" = true ]"
eq "the mode button is a 28 pt wide slot" "$(rects | jq -r '.mode[2] | floor')" "28"
eq "it sits right of the session menu and left of the processes button" \
  "$(rects | jq -r '.session[0] < .mode[0] and .mode[0] < .processes[0]')" "true"
if [ -n "${WHEEL_SHOTS:-}" ]; then app_post "/window/snapshot?path=$WHEEL_SHOTS/mode-orchestrator.png" >/dev/null && echo "     shot $WHEEL_SHOTS/mode-orchestrator.png"; fi
cat >"$INST/wheel.toml" <<'TOML'
[[title.button]]
id = "mode"
hidden = true
TOML
poll 10 sh -c "[ \"\$(curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/geometry | jq -r '.title_buttons | has(\"mode\")')\" = false ]"
eq "a hidden mode entry removes the button" "$(rects | jq -r 'has("mode")')" "false"
finish
