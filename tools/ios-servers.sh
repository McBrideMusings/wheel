#!/bin/bash
# Check the iPhone app with two paired wheelds (wheel-2aln.10, ADR-0057): two throwaway wheelds
# ("alpha" teal, "beta" orange) with remote listeners on loopback; one launch pastes both pairing
# codes; the Keychain keeps both and a relaunch reconnects to both; showing beta's session from home
# shows it, and wheel client ls lists the phone on beta alone; moving the second machine to the top in
# Settings reorders home and survives a relaunch; the gear's machine row and the machine's ⋯ › Settings
# open one machine page; a rename from the phone or the CLI shows everywhere; with beta stopped home dims it.
# Keeps screenshots in $SHOTS (default $T/shots). Uses no GUI of the Mac; kills what it starts by pid.
#
#   WHEEL_IOS_APP=<built WheelPhone Wheel.app> UDID=<booted simulator> tools/ios-servers.sh
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
APP=${WHEEL_IOS_APP:?set WHEEL_IOS_APP to the built WheelPhone Wheel.app}
UDID=${UDID:?set UDID to a booted simulator}
BUNDLE=com.piercemakes.wheel.phone
T=/private/tmp/claude/wheel/ios-servers
SHOTS=${SHOTS:-$T/shots}
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
stop_all() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; xcrun simctl terminate "$UDID" "$BUNDLE" > /dev/null 2>&1; }
trap stop_all EXIT

# start <name> <colour>: a wheeld under $T/<name>, its CLI port in PORT_<name>, its pid in PID_<name>.
start() {
  local name=$1 color=$2 port remote
  port=$(free_port); remote=$(free_port)
  mkdir -p "$T/$name/support" "$T/$name/logs"
  [ -f "$T/$name/machine.toml" ] || printf '[remote]\nlisten = "127.0.0.1:%s"\n[server]\nname = "%s"\ncolor = "%s"\n' "$remote" "$name" "$color" > "$T/$name/machine.toml"
  "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$port" --support-dir "$T/$name/support" --machine-file "$T/$name/machine.toml" \
    --log-dir "$T/$name/logs" --cli "$WHEEL" >> "$T/$name/wheeld.out" 2>&1 &
  local pid=$!
  PIDS+=("$pid")
  eval "PORT_$name=$port PID_$name=$pid"
  for _ in $(seq 1 100); do
    [ -f "$T/$name/support/token" ] && nc -z 127.0.0.1 "$port" > /dev/null 2>&1 && return
    sleep 0.2
  done
}
w() { local name=$1; shift; local port; eval "port=\$PORT_$name"
  env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$port/ws" --token-file "$T/$name/support/token" "$@"; }
LOG() { echo "$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"; }
launch() { xcrun simctl terminate "$UDID" "$BUNDLE" > /dev/null 2>&1; : > "$(LOG)" 2>/dev/null
  env SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off "$@" xcrun simctl launch "$UDID" "$BUNDLE" > /dev/null; }
wait_log() { for _ in $(seq 1 60); do grep -q "$1" "$(LOG)" 2>/dev/null && return 0; sleep 0.5; done; return 1; }
phone_view() { w "$1" client ls --json | python3 -c '
import json, sys
print(" ".join(win.get("session") or "-" for c in json.load(sys.stdin) for win in c.get("windows", []) if win.get("window") == "phone"))'; }

rm -rf "$T"; mkdir -p "$SHOTS"
start alpha teal
start beta orange
for n in alpha beta; do w "$n" space new --dir "$T" --name "$n-space" > /dev/null; done
WORK=$(w beta session new work)
w beta space new --dir "$T" --name beta-work --session "$WORK" > /dev/null

xcrun simctl uninstall "$UDID" "$BUNDLE" > /dev/null 2>&1
xcrun simctl keychain "$UDID" reset > /dev/null 2>&1
xcrun simctl install "$UDID" "$APP"
CODES="[$(w alpha remote pair --address 127.0.0.1),$(w beta remote pair --address 127.0.0.1)]"
launch SIMCTL_CHILD_WHEEL_PAIR_JSON="$CODES"
wait_log "server alpha id" && wait_log "server beta id" && pass "both codes pair (phone.log names servers alpha and beta)" || fail "both codes pair"
[ "$(w alpha remote devices | grep -c connected)" -ge 1 ] && [ "$(w beta remote devices | grep -c connected)" -ge 1 ] \
  && pass "each wheeld lists the phone as a connected device" || fail "each wheeld lists the phone"
sleep 3
xcrun simctl io "$UDID" screenshot "$SHOTS/two-servers.png" > /dev/null 2>&1

launch SIMCTL_CHILD_WHEEL_SHOW_SESSION=alpha/Main
wait_log "servers: 2 paired" && pass "a relaunch reads two pairings from the Keychain" || fail "a relaunch reads two pairings (log: $(grep 'servers:' "$(LOG)" | tail -1))"
wait_log "showing server alpha" && pass "showing alpha's Main from home shows alpha" || fail "showing alpha's Main from home shows alpha"
sleep 3
[ -n "$(phone_view alpha)" ] && [ -z "$(phone_view beta)" ] && pass "client ls: the phone on alpha ($(phone_view alpha)), none on beta" \
  || fail "client ls after alpha (alpha '$(phone_view alpha)', beta '$(phone_view beta)')"
xcrun simctl io "$UDID" screenshot "$SHOTS/alpha-shown.png" > /dev/null 2>&1

launch SIMCTL_CHILD_WHEEL_SHOW_SESSION=beta/work
wait_log "showing server beta" && wait_log "switch to session $WORK" && pass "showing beta's work from home shows beta's session work" || fail "showing beta's work from home"
sleep 3
[ "$(phone_view beta)" = "$WORK" ] && [ -z "$(phone_view alpha)" ] && pass "client ls: the phone on beta's work ($WORK), none on alpha" \
  || fail "client ls after beta (alpha '$(phone_view alpha)', beta '$(phone_view beta)')"
xcrun simctl io "$UDID" screenshot "$SHOTS/beta-shown.png" > /dev/null 2>&1

# Pairing alpha again replaces its entry in place: still two servers, and the relaunch reads two.
launch SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w alpha remote pair --address 127.0.0.1)"
wait_log "paired again; the new pairing replaces it" && pass "a new code for alpha replaces alpha's pairing" || fail "a new code for alpha replaces alpha's pairing"
launch
wait_log "servers: 2 paired" && pass "after the re-pair the Keychain holds two pairings" || fail "after the re-pair (log: $(grep 'servers:' "$(LOG)" | tail -1))"

# Settings' machine list: moving the second machine above the first (as its drag does) reorders home and the
# Keychain list, which a relaunch reads back. Pairing both in one launch keeps them in the order they
# connected, so the check reads that order first.
# first_name: the server phone.log lists first in this launch's `servers: … order <ids>` line.
first_name() { local id; id=$(grep -o 'order [^ ]*' "$(LOG)" | tail -1 | awk '{print $2}')
  wait_log "id $id" && grep -o "server [^ ]* id $id" "$(LOG)" | tail -1 | awk '{print $2}'; }
launch SIMCTL_CHILD_WHEEL_SETTINGS=1
wait_log "home: open settings" && sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/machines-before.png" > /dev/null 2>&1
FIRST=$(first_name); SECOND=$([ "$FIRST" = alpha ] && echo beta || echo alpha)
launch SIMCTL_CHILD_WHEEL_MOVE_SERVER=1,0
wait_log "servers reordered: $SECOND, $FIRST" && pass "moving $SECOND above $FIRST reorders the list ($SECOND, $FIRST)" \
  || fail "moving $SECOND above $FIRST (log: $(grep 'reordered' "$(LOG)" | tail -1))"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/home-reordered.png" > /dev/null 2>&1
launch SIMCTL_CHILD_WHEEL_SETTINGS=1
wait_log "home: open settings" && sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/machines-after.png" > /dev/null 2>&1
[ "$(first_name)" = "$SECOND" ] && pass "a relaunch reads $SECOND first from the Keychain" || fail "after the move (log: $(grep 'servers:' "$(LOG)" | tail -1))"
launch SIMCTL_CHILD_WHEEL_MOVE_SERVER=1,0
wait_log "servers reordered: $FIRST, $SECOND" && pass "moving $FIRST back restores $FIRST, $SECOND" || fail "moving $FIRST back"

# One machine page, two ways in: the gear's machine row and the machine's ⋯ › Settings on home.
launch SIMCTL_CHILD_WHEEL_SETTINGS=machine:beta
wait_log "machine page beta shown" && pass "the gear's beta row opens beta's machine page" || fail "the gear's beta row (log: $(grep 'home:' "$(LOG)" | tail -1))"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/machine-via-settings.png" > /dev/null 2>&1
launch SIMCTL_CHILD_WHEEL_MACHINE=beta
wait_log "machine page beta shown" && pass "beta's ⋯ › Settings opens the same machine page" || fail "beta's ⋯ › Settings (log: $(grep 'home:' "$(LOG)" | tail -1))"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/machine-via-menu.png" > /dev/null 2>&1

# A rename from the phone is kept on beta as server.name, which every client reads; one from another
# client reaches the phone without a reconnect, through the settings broadcast.
launch SIMCTL_CHILD_WHEEL_RENAME=beta:beta-studio
wait_log "server renamed by its settings: name beta-studio" && pass "the phone's rename shows on the phone (server.name beta-studio)" \
  || fail "the phone's rename (log: $(grep 'rename\|renamed' "$(LOG)" | tail -2 | tr '\n' ' '))"
[ "$(w beta config get server.name)" = beta-studio ] && pass "beta keeps server.name = beta-studio" || fail "beta's server.name is '$(w beta config get server.name)'"
sleep 1
xcrun simctl io "$UDID" screenshot "$SHOTS/renamed.png" > /dev/null 2>&1
w beta config set server.name beta --machine > /dev/null
wait_log "server renamed by its settings: name beta colour" && pass "a rename from the CLI reaches the phone without a reconnect" \
  || fail "a rename from the CLI (log: $(grep 'renamed' "$(LOG)" | tail -1))"

kill "$PID_beta"; sleep 4
xcrun simctl io "$UDID" screenshot "$SHOTS/beta-down.png" > /dev/null 2>&1

# alpha revokes the phone while it is shown: the Add Remote Host screen offers beta (down) and Forget alpha.
DEV=$(w alpha remote devices | grep -o '^d[0-9]*' | sort -V | tail -1)  # the newest: the re-pair made it
launch SIMCTL_CHILD_WHEEL_SHOW_SESSION=alpha/Main
wait_log "home: show session alpha/Main" && w alpha remote revoke "$DEV" > /dev/null
wait_log "refused this phone's credential" && pass "alpha refuses the revoked phone" || fail "alpha refuses the revoked phone"
sleep 2
xcrun simctl io "$UDID" screenshot "$SHOTS/alpha-revoked.png" > /dev/null 2>&1


[ "$FAILS" -eq 0 ] && echo "ALL PASS" || { echo "$FAILS FAILED"; exit 1; }
