#!/usr/bin/env bash
# § iOS plugin pages (ADR-0080): the iPhone app shows a plugin pane's page, the one its backend serves
# and the one wheeld serves from the package, over wheeld's remote listener at a non-loopback
# address, with the backend's port closed to that address. The page reads an event stream and posts
# (plugin-page-fixture.sh), and loads again when a watched file is saved. A pane that runs a Luau script
# still runs it.
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool
# simulator. WHEEL_IOS_HOST as in ios-web.sh. WHEEL_SHOTS=<dir> keeps the pictures.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
HOST="${WHEEL_IOS_HOST:-$(ifconfig | awk '/inet / && $2 != "127.0.0.1" { print $2; exit }')}"
UDID=""
ios_cleanup() { [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
[ -n "$HOST" ] || { echo "no non-loopback address; set WHEEL_IOS_HOST" >&2; exit 2; }
case "$HOST" in 127.*) echo "WHEEL_IOS_HOST must not be loopback" >&2; exit 2 ;; esac

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "0.0.0.0:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ"
plugin_pages "$PROJ"
w space new --dir "$PROJ" >/dev/null
export WHEEL_SPACE="$(w space ls | jget spaces.0.id)"
SERVED="$(w space ls | jget spaces.0.root.id)"
FOLDER="$(w pane split "$SERVED" right)"
SCRIPT="$(w pane split "$FOLDER" right)"
AGENT="$(w pane split "$SCRIPT" right)"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
for p in "$SERVED:served" "$FOLDER:folder" "$SCRIPT:script"; do
  w pane kind "${p%%:*}" plugin --plugin "${p##*:}" --plugin-pane main >/dev/null || fail "pane kind ${p##*:}"
done

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
PLOG=""
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }
# open_at <page> [VAR=value ...]: the app from cold, on the space's page <page> (1-based). The first
# launch pairs; a second code would add the same wheeld again and load every page twice.
open_at() {
  local at="$1"; shift
  xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1
  env "$@" SIMCTL_CHILD_WHEEL_START_SPACE=proj SIMCTL_CHILD_WHEEL_START_PAGE="$at" \
    xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
  PLOG="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"
}
shot() { [ -n "${WHEEL_SHOTS:-}" ] && mkdir -p "$WHEEL_SHOTS" && xcrun simctl io "$UDID" screenshot "$WHEEL_SHOTS/ios-$1.png" >/dev/null 2>&1 && echo "     shot $WHEEL_SHOTS/ios-$1.png"; return 0; }

open_at 1 SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address "$HOST")"
check "the phone pairs at $HOST" poll 40 plog "connected to wss://$HOST:$RPORT/ws"
check "2: the phone opens the page the manifest names" poll 30 plog "web pane $SERVED page wheel-page://pages/artifacts/$SERVED/web/pages/index.html -> 200"
check "2: the page read its event stream on the phone" saw 30 '[.seen[] | select(.phone)][-1].ticks' 3
eq "2: its relative stylesheet applied" "$(seen '[.seen[] | select(.phone)][-1].background')" "rgb(18, 74, 60)"
eq "2: its post came back whole" "$(seen '[.seen[] | select(.phone)][-1].posted')" "grün"
BPORT="$(w plugin ls --json | jq -r '.. | objects | select(.id? == "served") | .backend.port')"
check "2: the backend's port $BPORT is closed at $HOST" sh -c "! nc -z -w 2 $HOST $BPORT"
sleep 2; shot served
check "4: the phone loads the page wheeld serves from the folder" poll 30 plog "web pane $FOLDER page wheel-page://pages/artifacts/$FOLDER/web/pages/index.html -> 200"
check "4: and its stylesheet" poll 10 plog "web pane $FOLDER page wheel-page://pages/artifacts/$FOLDER/web/look.css -> 200"

loads() { grep -c "web pane $SERVED page wheel-page://pages/artifacts/$SERVED/web/pages/index.html -> 200" "$PLOG"; }
eq "2: one page is loaded, once" "$(loads)" "1"
sed -i '' 's/rgb(18, 74, 60)/rgb(120, 60, 20)/' "$PROJ/.wheel/plugins/served/web/look.css"
check "a watched file's save loads the page again on the phone" saw 15 '[.seen[] | select(.phone)][-1].background' "rgb(120, 60, 20)"
sleep 1; shot reloaded

check "a pane with a script still runs it" poll 20 plog "plugin pane $SCRIPT: script/main.luau, reloads 0, error none"
check "and none is run for a pane with a page" sh -c "! grep -q 'plugin pane $SERVED:' '$PLOG'"
# The app opens on the page it last showed and moves to the asked one later, so a picture waits for the move.
open_at 2; check "the phone moves to the folder page" poll 60 plog "start page 2"; sleep 2; shot folder
open_at 3; check "the phone moves to the script pane" poll 60 plog "start page 3"; sleep 2; shot script

[ "$FAIL" -eq 0 ] || { echo "--- phone.log"; tail -40 "$PLOG"; echo "--- wheeld.log"; grep -E "artifact|remote|refused|plugin" "$(LOG)" | tail -20 | cut -c1-300; }
finish
