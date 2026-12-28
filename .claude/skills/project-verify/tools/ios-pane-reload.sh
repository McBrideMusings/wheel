#!/usr/bin/env bash
# § Reload any pane (ADR-0065), on the iPhone, with real taps by WheelPhoneUITests/PaneReloadUITests: each pane
# kind's ⋯ Reload, the busy terminal's question, a mirror, a browser on a page
# that never finishes loading and on Back to one, and a browser's menu holding one Reload.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
WHEEL_LOG="info,wheeld::web=debug" start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/site"
plugin_pages "$PROJ"
cp "$REPO/daemon/plugins/sample/main.luau" "$PROJ/.wheel/plugins/script/main.luau"
printf '<!doctype html><title>site</title><h1>Web artifact</h1>\n' >"$PROJ/site/index.html"
printf '[artifacts.site]\npath = "site"\n' >"$PROJ/wheel.toml"

S="$(w space new --dir "$PROJ")"
export WHEEL_SPACE="$S"
SERVED="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
SCRIPT="$(w pane split "$SERVED" right)"
WEB="$(w pane split "$SERVED" down)"
BROWSER="$(w pane split "$SCRIPT" down)"
AGENT="$(w pane split "$SCRIPT" right)"
IDLE="$(w pane split "$AGENT" down)"
BUSY="$(w pane split "$IDLE" down)"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
w pane start "$IDLE" terminal >/dev/null
w pane start "$BUSY" terminal >/dev/null
w pane kind "$SERVED" plugin --plugin served --plugin-pane main >/dev/null || fail "pane kind served"
w pane kind "$SCRIPT" plugin --plugin script --plugin-pane main >/dev/null || fail "pane kind script"
w pane kind "$WEB" web --artifact site >/dev/null || fail "pane kind web"
w pane kind "$BROWSER" browser --page "$(BASE)/nothing" >/dev/null || fail "pane kind browser"
MIRROR="$(w pane mirror "$WEB" --space "$S")"
term_of() { w space ls | jq -r --arg p "$1" '.. | objects | select(.id? == $p and .node? == "pane") | .term'; }
w term send "$(term_of "$BUSY")" 'sleep 300' --enter >/dev/null

HPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
HITS="$SCR/hits"
: >"$HITS"
bg python3 "$CHECKS_DIR/hang-server.py" "$HPORT" "$HITS" 2>/dev/null
hits() { grep -cx "$1" "$HITS"; }
asked() { poll 20 eval "[ \$(hits '$1') -ge $2 ]"; }
at() { [ "$(w pane eval "$BROWSER" --on phone 'location.pathname + location.search' 2>/dev/null | jq -r . 2>/dev/null)" = "/$1" ]; }
visit() { w pane page "$BROWSER" "http://127.0.0.1:$HPORT/$1" --on phone >/dev/null && poll 20 at "$1" || fail "pane page $1"; }

count() { grep -cE "$1" "$(LOG)"; }
# The pages the phone fetched for pane $1, from phone.log.
fetched() { plog . ; grep -cE "web pane $1 page [^ ]+/artifacts/$1/ -> " "$PLOG"; }
fetched_over() { poll 15 eval "[ \$(fetched $1) -gt $2 ]"; }
reloads() { count "reload.*pane=$1( |$)"; }
ios_before_test() { xcrun simctl boot "$UDID" >/dev/null 2>&1; xcrun simctl ui "$UDID" appearance light; }
ios_ui_start PaneReloadUITests/testPaneReload WHEEL_PANE_SERVED="$SERVED" WHEEL_PANE_SCRIPT="$SCRIPT" WHEEL_PANE_WEB="$WEB" \
  WHEEL_PANE_MIRROR="$MIRROR" WHEEL_PANE_BROWSER="$BROWSER" WHEEL_PANE_AGENT="$AGENT" WHEEL_PANE_IDLE="$IDLE" WHEEL_PANE_BUSY="$BUSY"

if step served-shown; then
  check "the phone loaded the served page" saw 30 '.seen[-1].phone' true
  sleep 2; N="$(seen '.seen | length')"; PID="$(w plugin ls --json | jq -r '.. | objects | select(.id? == "served") | .backend.pid')"
  ack served-shown
fi
if step dark; then xcrun simctl ui "$UDID" appearance dark; sleep 2; ack dark; fi
if step served; then
  check "Reload loads the page plugin pane's page again" saw 20 '.seen | length' "$((N + 1))"
  eq "the plugin's backend keeps running" "$(w plugin ls --json | jq -r '.. | objects | select(.id? == "served") | .backend.pid')" "$PID"
  ack served
fi
if step web-shown; then sleep 2; W="$(fetched "$WEB")"; ack web-shown; fi
if step web; then check "Reload loads the web pane's page again" fetched_over "$WEB" "$W"; ack web; fi
if step mirror-shown; then sleep 2; M="$(fetched "$MIRROR")"; R="$(reloads "$WEB")"; ack mirror-shown; fi
if step mirror; then
  check "a mirror's Reload reloads its own page" fetched_over "$MIRROR" "$M"
  check "and asks wheeld to reload its source" poll 10 sh -c "[ \$(grep -cE 'reload.*pane=$WEB( |\$)' '$(LOG)') -gt $R ]"
  ack mirror
fi
if step agent-shown; then R="$(reloads "$AGENT")"; ack agent-shown; fi
if step agent; then check "Reload reloads the agent" poll 15 sh -c "[ \$(grep -cE 'reload.*pane=$AGENT( |\$)' '$(LOG)') -gt $R ]"; ack agent; fi
if step idle-shown; then T="$(term_of "$IDLE")"; ack idle-shown; fi
changed() { [ "$(term_of "$1")" != "$2" ]; }
if step idle; then check "an idle shell starts again with no question" poll 15 changed "$IDLE" "$T"; T="$(term_of "$BUSY")"; ack idle; fi
if step cancelled; then eq "Cancel keeps the busy shell" "$(term_of "$BUSY")" "$T"; ack cancelled; fi
if step confirmed; then check "yes starts a new shell" poll 15 changed "$BUSY" "$T"; ack confirmed; fi
if step browser-loading; then
  # wheeld forwards a loopback port only when a browser pane's home names it.
  w pane home "$BROWSER" "http://127.0.0.1:$HPORT/" >/dev/null || fail "pane home"
  w pane page "$BROWSER" "http://127.0.0.1:$HPORT/hang" --on phone >/dev/null || fail "pane page hang"
  check "the phone's browser asked for the hanging page" asked /hang 1
  ack browser-loading
fi
if step browser-reloaded; then
  check "the browser bar's Reload loads a page still loading again" asked /hang 2
  w pane reload "$BROWSER" >/dev/null
  check "and so does wheel pane reload" asked /hang 3
  ack browser-reloaded
fi
if step browser-back-loading; then
  # Back to a page that no longer answers, past what WebKit's back/forward cache keeps.
  for page in once next 'next?1' 'next?2' 'next?3' 'next?4' 'next?5'; do visit "$page"; done
  eq "one request for the page that answers once" "$(hits /once)" 1
  w pane eval "$BROWSER" --on phone 'history.go(-6)' >/dev/null
  check "Back asks the server for the page again" asked /once 2
  ack browser-back-loading
fi
if step browser-back-reloaded; then
  check "the browser bar's Reload loads the page Back is waiting on" asked /once 3
  w pane reload "$BROWSER" >/dev/null
  check "and so does wheel pane reload" asked /once 4
  eq "and no other page was asked for again" "$(hits '/next?5')" 1
  ack browser-back-reloaded
fi

ios_ui_finish reload
finish
