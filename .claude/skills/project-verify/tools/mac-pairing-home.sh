#!/usr/bin/env bash
# The hidden Mac app pairs with a remote wheeld under the checks' scratch HOME without touching
# the Keychain: the credential lands in servers.rs's CREDENTIAL_FILE (0600) under that HOME, so
# macOS never shows "Keychain Not Found" on the person's screen.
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
finish
