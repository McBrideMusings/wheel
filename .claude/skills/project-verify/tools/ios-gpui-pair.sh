#!/usr/bin/env bash
# § GPUI iPhone app pairing (wheel-po47i.11): the app pairs with a wheeld from a launch code, keeps
# the credential in the Keychain and reconnects from it on the next launch with no code. A build
# the Keychain refuses (an unsigned one has no application identifier, OSStatus -34018) fails here.
#
# Needs WHEEL_IOS_GPUI_APP: the built WheelGPUI.app for the simulator (`make -C clients/gpui
# ios-sim` leaves it in clients/gpui/target/ios/build/Build/Products/Debug-iphonesimulator), and a
# pool simulator. The app logs to its console, which each launch keeps in a file.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.gpui
UDID=""; CPID=""
ios_cleanup() {
  [ -n "$CPID" ] && kill "$CPID" 2>/dev/null
  [ -n "$UDID" ] && { xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1; xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1; "$SIM" release >/dev/null 2>&1; }
  cleanup
}
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_GPUI_APP:-}" ] || { echo "set WHEEL_IOS_GPUI_APP to the built WheelGPUI.app (make -C clients/gpui ios-sim)" >&2; exit 2; }

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_GPUI_APP"

# launch <log> [VAR=value...]: start the app with those variables, its console kept in <log>.
launch() {
  local out="$1"; shift
  [ -n "$CPID" ] && kill "$CPID" 2>/dev/null
  env "$@" xcrun simctl launch --console-pty --terminate-running-process "$UDID" "$BUNDLE" >"$out" 2>&1 &
  CPID=$!
}
said() { grep -aq -- "$2" "$1" 2>/dev/null; }
connected() { w remote devices | grep '^d1 ' | grep -qv 'not connected'; }

code="$(w remote pair --address 127.0.0.1)"
launch "$SCR/first.log" "SIMCTL_CHILD_WHEEL_IOS_PAIR=$code"
check "the app pairs from the launch code" poll 30 said "$SCR/first.log" "wheel-ios: paired with "
check "the Keychain takes the credential" sh -c "! grep -aq 'keeping the credential in the Keychain' '$SCR/first.log'"
check "wheeld lists the app as a connected device" poll 30 connected
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
check "no credential file is left in the app's folder" sh -c "[ -z \"\$(find '$DATA' -name '*credential*')\" ]"

xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1
check "the app is gone from wheeld after it quits" poll 30 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' remote devices | grep '^d1 ' | grep -q 'not connected'"
launch "$SCR/second.log"
check "relaunched with no code, the app connects again" poll 30 said "$SCR/second.log" " is up"
check "wheeld lists it as connected again" poll 30 connected
[ "$FAIL" -eq 0 ] || { echo "--- first launch"; grep -a "wheel-ios" "$SCR/first.log" | grep -av -- "$code" | tail -20; echo "--- second launch"; grep -a "wheel-ios" "$SCR/second.log" | tail -20; }
finish
