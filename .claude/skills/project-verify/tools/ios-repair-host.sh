#!/usr/bin/env bash
# § iOS refused server (ADR-0062): from a revoked phone's own screen, pairing the same wheeld again
# keeps unsaved file edits and chat drafts, a refused code drops nothing, and pairing another wheeld
# drops the first one's and keys web storage by the new one. Drives RepairHostUITests on a pool
# simulator against this script's own two daemons.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone for the simulator. Run with
# `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

free_after() { local p=$(($1 + 1)); while ! port_free "$p"; do p=$((p + 1)); done; echo "$p"; }
PORT="$(pick_port)"; RPORT="$(free_after "$PORT")"; BPORT="$(free_after "$RPORT")"; BRPORT="$(free_after "$BPORT")"
INSTB="$SCR/inst-b"
BPID=""
trap '[ -n "$BPID" ] && kill "$BPID" 2>/dev/null; ios_cleanup' EXIT

use_fake_agent
mkdir -p "$INSTB" "$SCR/logs-b"
cp "$INST/wheel.toml" "$INSTB/wheel.toml"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$BRPORT" >>"$INSTB/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
SHELL=/bin/sh "$WHEELD" --listen "127.0.0.1:$BPORT" --support-dir "$INSTB" --machine-file "$INSTB/wheel.toml" \
  --log-dir "$SCR/logs-b" --cli "$WHEEL" --state-file "$SCR/spaces-b.json" \
  --usage-fixture "$(dirname "${BASH_SOURCE[0]}")/no-usage.json" >>"$SCR/wheeld-b.out" 2>&1 &
BPID=$!
wb() { "$WHEEL" --url "ws://127.0.0.1:$BPORT/ws" --token-file "$INSTB/token" "$@"; }
check "the second wheeld answers" poll 100 wb status

# layout <cli> <folder> <text>: a space with an agent chat and a Files pane; prints "<chat> <files>".
layout() {
  local cli="$1" dir="$2" s chat files
  mkdir -p "$dir"
  printf '%s\n' "$3" >"$dir/notes.txt"
  s="$($cli space new --dir "$dir")"
  chat="$($cli space ls | jq -r --arg s "$s" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
  $cli pane start "$chat" agent >/dev/null
  files="$($cli pane split "$chat" right)"
  $cli pane kind "$files" files --dir "$dir" >/dev/null
  echo "$chat $files"
}
read -r CHAT FILES <<<"$(layout w "$SCR/first" "kept by A")"
read -r CHATB FILESB <<<"$(layout wb "$SCR/other" "kept by B")"
IDA="$(w status --json | jq -r .host.id)"
IDB="$(wb status --json | jq -r .host.id)"

revoke() {
  local d
  d="$(w remote devices | awk '/connected/ {print $1; exit}')"
  w remote revoke "$d" >/dev/null
}

ios_ui_start RepairHostUITests/testPairingARefusedHostAgain \
  WHEEL_ADDRESS_A="https://127.0.0.1:$RPORT" WHEEL_ADDRESS_B="https://127.0.0.1:$BRPORT" \
  WHEEL_CHAT="$CHAT" WHEEL_FILES="$FILES" \
  WHEEL_CHAT_B="$CHATB" WHEEL_FILES_B="$FILESB"

dropped() { plog . && grep -c "dropping what was read from" "$PLOG"; }
if step typed; then
  revoke
  { wb remote pair --address 127.0.0.1 | sed 's/"token":"/"token":"x/'; w remote pair --address 127.0.0.1; } >"$SYNC/answer"
  mv "$SYNC/answer" "$SYNC/ack-typed"
fi
if step same; then
  eq "pairing A again, after a refused code, drops nothing" "$(dropped)" 0
  check "the edits made before pairing again are the ones saved on A" poll 10 grep -q "unsaved" "$SCR/first/notes.txt"
  revoke
  wb remote pair --address 127.0.0.1 >"$SYNC/answer"
  mv "$SYNC/answer" "$SYNC/ack-same"
fi
if step other; then
  eq "pairing B drops what was read from A" "$(dropped)" 1
  check "web storage is keyed by B" plog "web storage keyed by server $IDB"
  check "the drop names both servers" plog "server $IDB is not $IDA"
  ack other
fi
ios_ui_finish repair
finish
