#!/usr/bin/env bash
# The hidden Mac app pairs with a remote wheeld under the checks' scratch HOME without touching
# the Keychain: the credential lands in servers.rs's CREDENTIAL_FILE (0600) under that HOME, so
# macOS never shows "Keychain Not Found" on the person's screen. Then the device is revoked: the app
# says to pair again and stops dialling. SHOTS=<dir> saves Settings › Connections in that state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
w space new --dir "$SCR/a" >/dev/null
launch_app

CRED="$APP_HOME/Library/Application Support/wheel-gpui/wheel-gpui-server-credentials.json"
code="$(w remote pair --address 127.0.0.1)"
app_post "/rename?kind=server&action=commit&name=https%3A%2F%2F127.0.0.1%3A$RPORT" >/dev/null
app_post "/rename?kind=server&action=commit&name=$(printf '%s' "$code" | jq -sRr @uri)" >/dev/null
check "the app pairs and keeps the credential in the scratch-HOME file" poll 20 test -s "$CRED"
check "the credential file is readable by its owner only" sh -c "[ \"\$(stat -f %Lp '$CRED')\" = 600 ]"
check "the file holds one credential" sh -c "[ \"\$(jq 'length' '$CRED')\" = 1 ]"
check "the daemon lists the app as a paired device" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' remote devices | grep -q '^d1 '"
check "the app has presented its credential, so the pairing is complete" poll 20 sh -c "jq -e '.[0] | has(\"pending_until_ms\") | not' '$INST/devices.json'"
server='.directory[] | select(.server != "local")'
check "the app connects to the host" wait_st "[$server | .up] == [true]" 20
w remote revoke d1 >/dev/null
check "a revoked app says to pair again" wait_st "[$server | .unpaired] == [true]" 20
refusals() { cat "$LOGS"/wheeld.log* | grep -c 'refused: missing or wrong token'; }
before="$(refusals)"
# Longer than the two seconds the app otherwise retries at.
sleep 6
check "and does not dial again with the refused credential" test "$(refusals)" = "$before"
if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  app_post "/settings?action=open" >/dev/null
  app_post "/settings?action=tab&tab=connections" >/dev/null
  # The first draw after opening makes the Settings window; the next pictures it.
  for _ in 1 2; do sleep 1; app_post "/window/snapshot?of=settings&path=$SHOTS/settings-pair-again.png" >/dev/null; done
  app_post "/settings?action=close" >/dev/null
  app_post "/window/snapshot?path=$SHOTS/window-pair-again.png" >/dev/null
fi
finish
