#!/usr/bin/env bash
# § iOS keyboard: hidden by a drag or a tap on the conversation, the composer does not take it back; a
# sideways swipe with it up changes pane. Touches go in
# through idb (brew idb-companion, pip fb-idb) and are judged by phone.log. Needs WHEEL_IOS_DERIVED_DATA: a simulator
# build of WheelPhone.
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
APP="$(ls -d "${WHEEL_IOS_DERIVED_DATA:-}"/Build/Products/*-iphonesimulator/Wheel.app 2>/dev/null | head -1)"
[ -d "$APP" ] || { echo "set WHEEL_IOS_DERIVED_DATA to a simulator build of WheelPhone" >&2; exit 2; }
CPID=""; UDID=""
kbd_cleanup() { [ -n "$CPID" ] && kill "$CPID" 2>/dev/null; [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap kbd_cleanup EXIT

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null
P2="$(w pane split "$P" right)"
w pane start "$P2" agent >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$APP"
# A simulator that thinks a hardware keyboard is attached keeps the on-screen one away.
xcrun simctl spawn "$UDID" defaults write com.apple.keyboard.preferences AutomaticMinimizationEnabled -bool false
xcrun simctl spawn "$UDID" defaults write com.apple.keyboard.preferences HardwareKeyboardLastSeen -bool false
xcrun simctl spawn "$UDID" defaults write com.apple.Preferences AutomaticMinimizationEnabled -bool false
SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_FORGET_SERVERS=1 \
  SIMCTL_CHILD_WHEEL_START_SPACE=proj SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
PLOG="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"
check "the phone opens the space" poll 40 grep -q "home: start space proj" "$PLOG"
sleep 5

# idb_companion loads SimulatorKit from the developer directory's PrivateFrameworks. An Xcode that keeps it in
# SharedFrameworks gets a copy of its layout made of links, the framework where idb looks and Info.plist one level up.
DEV="$(xcode-select -p)"
if [ ! -d "$DEV/Library/PrivateFrameworks/SimulatorKit.framework" ]; then
  X="$SCR/Xcode.app/Contents"
  mkdir -p "$X/Developer/Library/PrivateFrameworks"
  for f in "$DEV"/../*; do [ "${f##*/}" = Developer ] || ln -s "$f" "$X/"; done
  for f in "$DEV"/*; do [ "${f##*/}" = Library ] || ln -s "$f" "$X/Developer/"; done
  for f in "$DEV"/Library/*; do [ "${f##*/}" = PrivateFrameworks ] || ln -s "$f" "$X/Developer/Library/"; done
  ln -s "$DEV/../SharedFrameworks/SimulatorKit.framework" "$X/Developer/Library/PrivateFrameworks/"
  DEV="$X/Developer"
fi

SOCK="/tmp/wheel-kbd-idb-$$.sock"
DEVELOPER_DIR="$DEV" idb_companion --udid "$UDID" --grpc-domain-sock "$SOCK" >"$SCR/companion.log" 2>&1 &
CPID=$!
sleep 4
I() { idb --companion "$SOCK" "$@"; }
count() { grep -c -- "$1" "$PLOG"; }

# Points on the pool's 402x874 iPhone: the composer with the keyboard down, and the conversation above it.
for gesture in drag tap; do
  shown="$(count 'keyboard up, top')"
  I ui tap 150 800
  check "the keyboard is up before the $gesture" poll 20 bash -c "[ \$(grep -c 'keyboard up, top' '$PLOG') -gt $shown ]"
  sleep 2
  ups="$(count 'composer: keyboard up')"
  if [ "$gesture" = drag ]; then I ui swipe --duration 1 200 250 200 420; else I ui tap 200 250; fi
  check "the $gesture hides the keyboard" poll 20 grep -q "transcript $gesture: keyboard hidden" "$PLOG"
  sleep 3
  eq "the composer leaves it hidden after the $gesture" "$(count 'composer: keyboard up')" "$ups"
done
# A sideways drag with the keyboard up is the pager's: the next pane shows, and the keyboard stays closed.
shown="$(count 'keyboard up, top')"
I ui tap 150 800
check "the keyboard is up before the sideways swipe" poll 20 bash -c "[ \$(grep -c 'keyboard up, top' '$PLOG') -gt $shown ]"
sleep 2
ups="$(count 'composer: keyboard up')"
I ui swipe --duration 0.2 340 250 40 260
check "the sideways swipe changes pane" poll 20 grep -q "page $P2: keyboard" "$PLOG"
sleep 3
eq "no composer takes the keyboard after the swipe" "$(count 'composer: keyboard up')" "$ups"
finish
