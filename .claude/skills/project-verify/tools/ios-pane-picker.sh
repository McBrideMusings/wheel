#!/usr/bin/env bash
# Phone pane picker (wheel-16sk.3): an empty pane's page, driven with real typing and taps by
# WheelPhoneUITests/PanePickerUITests against this script's own wheeld: rest, typing, no match and no agents, the quick
# buttons and the field at one rect in all four, a plugin row, Return at rest and while typing, and Browser.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/wheel/.wheel/plugins"
ln -s "$REPO/plugins/gallery" "$SCR/wheel/.wheel/plugins/gallery"
S="$(w space new --dir "$SCR/wheel")"
P="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
printf '\n[[bookmarks]]\ntitle = "Handbook"\nurl = "https://example.org/docs"\n' >>"$SCR/wheel/wheel.toml"
for a in bead-board voice-beads dash; do (cd "$SCR/wheel" && w artifact new "$a" --space "$S" >/dev/null); done

sed -i '' '/^\[artifacts\.dash\]/,/^$/s/^title = .*/title = "Build numbers"/' "$SCR/wheel/wheel.toml"
eq "dash carries its own title" "$(w artifact ls --space "$S" --json | jq -r '.. | objects | select(.name? == "dash") | .title')" "Build numbers"

kind_of() { w pane ls --json | jq -r --arg p "$P" '.[] | select(.pane==$p) | .kind'; }
expect_kind() {
  local i
  for i in $(seq 1 40); do [ "$(kind_of)" = "$2" ] && break; sleep 0.25; done
  eq "$1" "$(kind_of)" "$2"
}
# The last rect the app logged for the quick buttons and the field: "buttons X,Y WxH field X,Y WxH".
# Fails when either was never logged.
rects() {
  plog . # sets PLOG
  local b f
  b="$(grep -o "picker $P buttons at .*" "$PLOG" | tail -1 | sed 's/.* at //')"
  f="$(grep -o "picker $P field at .*" "$PLOG" | tail -1 | sed 's/.* at //')"
  [ -n "$b" ] && [ -n "$f" ] && echo "buttons $b field $f"
}
# same_rects <desc>: the app logged both rects and they are the ones at rest.
same_rects() {
  local now
  if now="$(rects)"; then eq "$1" "$now" "$REST"; else fail "$1" "the app logged no position for the buttons or the field"; fi
}

ios_ui_start PanePickerUITests/testPanePicker
if step rest; then
  check "the app logs where the buttons and the field are" rects
  REST="$(rects)"; echo "at rest: $REST"
  check "the listing holds the gallery and built-in plugin panes, the three artifacts and the bookmark" plog "picker $P: query=\"\" .*plugins=2 artifacts=3 bookmarks=1"
  ack rest
fi
if step typing; then
  same_rects "typing moves neither the buttons nor the field"
  ack typing
fi
if step no-match; then
  same_rects "no match moves neither"
  eq "Return with no match left the pane empty" "$(kind_of)" empty
  ack no-match
fi
if step bookmark; then
  expect_kind "a tap on a bookmark opens a browser pane" browser
  check "on the bookmark's address" sh -c "'$WHEEL' --url 'ws://127.0.0.1:$PORT/ws' --token-file '$INST/token' space ls | grep -q 'https://example.org/docs'"
  w pane kind "$P" empty >/dev/null
  ack bookmark
fi
if step plugin; then
  expect_kind "a tap on the plugin row shows the plugin pane" plugin
  w pane kind "$P" empty >/dev/null
  ack plugin
fi
if step terminal; then
  expect_kind "Return on the empty field opens Terminal" terminal
  w pane kind "$P" empty >/dev/null
  ack terminal
fi
if step artifact; then
  expect_kind "Return while typing opens the best row" web
  check "phone.log names it" plog "picker $P: open artifact:project/voice-beads"
  w pane kind "$P" empty >/dev/null
  ack artifact
fi
if step browser; then
  eq "a cancelled address leaves the pane empty" "$(kind_of)" empty
  ack browser
fi
if step address; then
  expect_kind "Browser with an address opens a browser pane" browser
  check "on the typed page" sh -c "'$WHEEL' --url 'ws://127.0.0.1:$PORT/ws' --token-file '$INST/token' space ls | grep -q 'https://example.com'"
  w pane kind "$P" empty >/dev/null
  ack address
fi
if step agent; then
  expect_kind "a tap on Claude starts the agent" agent
  w pane kind "$P" empty >/dev/null
  ack agent
fi
for _ in $(seq 1 120); do grep -qE "Test Suite 'Selected tests' (passed|failed)" "$SCR/xcodebuild.log" && break; sleep 0.5; done
check "the picker test passed" grep -q "Test Suite 'Selected tests' passed" "$SCR/xcodebuild.log"
grep -E "error:|XCTAssert" "$SCR/xcodebuild.log" | head -10
plog . && cp "$PLOG" "$SHOTS/picker-first-phone.log"
kill "$TPID" 2>/dev/null; TPID=""

# Every agent's program missing: the buttons stay, off.
w config set agent.claude.command /nonexistent/claude --machine >/dev/null
w config set agent.codex.command /nonexistent/codex --machine >/dev/null
w config set agent.pi.command /nonexistent/pi --machine >/dev/null
"$SIM" release >/dev/null 2>&1; PLOG=""; rm -f "$SYNC"/*
ios_ui_start PanePickerUITests/testNoAgents
if step no-agents; then
  same_rects "no agents moves neither"
  check "all three agents are off" plog "picker $P: .*off=agent:claude,agent:codex,agent:pi"
  ack no-agents
fi
for _ in $(seq 1 120); do grep -qE "Test Suite 'Selected tests' (passed|failed)" "$SCR/xcodebuild.log" && break; sleep 0.5; done
check "the no-agents test passed" grep -q "Test Suite 'Selected tests' passed" "$SCR/xcodebuild.log"
kill "$TPID" 2>/dev/null; TPID=""

"$SIM" release >/dev/null 2>&1; PLOG=""; rm -f "$SYNC"/*
ios_ui_start PanePickerUITests/testNoPluginListing WHEEL_DROP_OPS=plugin_ls
if step no-plugin-listing; then
  check "phone.log says the listing has no plugin_ls" plog "wheeld has no plugin_ls"
  check "no plugin panes are listed" plog "picker $P: query=\"\" .*plugins=0 artifacts=3"
  ack no-plugin-listing
fi
ios_ui_finish picker
finish
