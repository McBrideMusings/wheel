#!/usr/bin/env bash
# iPhone pinch on a plugin pane (wheel-phpd.4): a pane script's `magnifyGesture` raises {magnification, ended} for a real
# two-finger pinch, and its `scaleEffect` shows the card at the script's zoom. Driven by the WheelPhoneUITests target
# (apple/iOS/UITests/PluginPinchUITests.swift) against this script's own wheeld: one space whose pane runs a script drawing
# a card labelled "zoom card". The test writes `$SYNC/step-<name>` after each step and waits for `$SYNC/ack-<name>`;
# this script reads the script's state from phone.log, then acknowledges. Shots: $WHEEL_SHOTS/pinch-<before|after>.png.
#
# Needs WHEEL_IOS_DERIVED_DATA: a derived data folder holding a `build-for-testing` of the WheelPhone scheme for the
# simulator (see project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
PKG="$PROJ/.wheel/plugins/zoom"
mkdir -p "$PKG/panes"
cat >"$PKG/wheel-plugin.toml" <<'TOML'
[plugin]
id = "zoom"
version = "0.1.0"

[[pane]]
id = "zoom"
title = "Zoom"
script = "panes/zoom.luau"
TOML
cat >"$PKG/panes/zoom.luau" <<'LUAU'
local function init(previous) return previous or { zoom = 1, raises = 0, ended = false } end
local function update(state, msg)
    if msg.type == "zoomed" then
        state.base = state.base or state.zoom
        state.zoom = state.base * msg.magnification
        state.raises = state.raises + 1
        state.ended = msg.ended
        if msg.ended then state.base = nil end
    end
    return state
end
local function view(state)
    return ui.Text{
        text = "zoom " .. string.format("%.3f", state.zoom),
        modifiers = {
            { frame = { width = 240, height = 160 } },
            { background = "controlBackground" },
            { accessibilityLabel = "zoom card" },
            { scaleEffect = state.zoom },
            { magnifyGesture = { type = "zoomed" } },
        },
    }
end
return { init = init, update = update, view = view }
LUAU
w space new "$PROJ" >/dev/null
PANE="$(w space ls --json | jget 0.panes.0)"
w pane kind "$PANE" plugin --plugin zoom --plugin-pane zoom >/dev/null

ios_ui_start PluginPinchUITests/testPinchScalesTheCard

if step shown; then
  check "the phone runs the zoom script at zoom 1" plog "plugin pane $PANE: zoom/panes/zoom.luau, reloads 0, error none, state .*\"zoom\":1"
  ack shown
fi
if step pinched; then
  plog . || true  # sets PLOG here; check runs plog in a subshell
  last="$(grep "plugin pane $PANE: " "$PLOG" | tail -1)"
  echo "last state: $last"
  check "the pinch raised more than once" grep -Eq '"raises":([2-9]|[1-9][0-9])' <<<"$last"
  check "the last raise ended the pinch" grep -q '"ended":true' <<<"$last"
  check "the script's zoom fell below 1 and stayed above 0" grep -Eq '"zoom":0\.[0-9]+' <<<"$last"
  echo "card frames: $(cat "$SYNC/frames" 2>/dev/null)"
  ack pinched
fi
ios_ui_finish pinch
