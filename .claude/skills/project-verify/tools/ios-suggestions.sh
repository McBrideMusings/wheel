#!/usr/bin/env bash
# § iPhone orchestrator chat (wheel-grl9.2.14): agent A's reply ends with an ```agents block naming agent B (waiting on a
# request) and a ```suggestions block, under a pane card for B. The phone draws the agents block as tool rows, the
# suggestions as chips above the composer, never the blocks as code; a tap on a chip (SuggestionsUITests, real taps)
# sends it as A's next message. A answers every prompt with that recorded reply (`wheel-fake-agent --replay`); B
# echoes. Shots: `$WHEEL_SHOTS/suggestions-chat.png` with the chips, `suggestions-sent.png` after the tap.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home). With SHOTS_ONLY=1
# it installs that build's app and shoots the chat without the UI test, so a build without SuggestionsUITests (the
# base commit's) shoots the same fixture. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
# The first agent started after `replay-once` appears answers with the dump; every later one echoes.
cat >"$SCR/agent.sh" <<EOF
#!/bin/sh
if [ -f "$SCR/replay-once" ]; then rm -f "$SCR/replay-once"; exec "$FAKE_AGENT" --replay "$SCR/dump.json" "\$@"; fi
exec "$FAKE_AGENT" "\$@"
EOF
chmod +x "$SCR/agent.sh"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$SCR/agent.sh" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
PB="$(w pane split "$PA" right)"
w pane start "$PB" agent >/dev/null
w pane rename "$PB" "Deploy watcher" >/dev/null
w agent send "$PB" "watching the deploy" >/dev/null
w agent wait "$PB" --timeout 20 >/dev/null
# NO_REQUEST=1 leaves B idle, so no request card sits over the composer and the pane card fits on the screen.
if [ -z "${NO_REQUEST:-}" ]; then
  bg w agent send "$PB" "permission described"
  check "B's request is waiting" poll 20 bash -c "[ -n \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file $INST/token perm list | jq -r '.[0].id // empty')\" ]"
fi

REPLY="$(printf 'The deploy is waiting on you.\n\n```agents\n%s wants to run rm -rf build\n%s is drafting the release notes\n```\n\nShall I let it run?\n\n```suggestions\nYes, push it\nNot yet\nShow me the diff\n```' "$PB" "$PA")"
jq -n --arg t "$REPLY" '{events: [{kind: "turn_start", at: 0}, {kind: "text", at: 10, text: $t}]}' >"$SCR/dump.json"
touch "$SCR/replay-once"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null
check "a pane card for B goes into A's transcript" w agent card --agent "$PA" --pane "$PB"
w agent send "$PA" "how is the deploy going?" >/dev/null
w agent wait "$PA" --timeout 20 >/dev/null
check "A's reply holds both blocks" bash -c "$WHEEL --url ws://127.0.0.1:$PORT/ws --token-file $INST/token agent read $PA | grep -q 'Show me the diff'"

if [ -n "${SHOTS_ONLY:-}" ]; then
  UDID="$("$SIM" acquire)"
  xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
  xcrun simctl install "$UDID" "$(ls -d "$DD"/Build/Products/*-iphonesimulator/Wheel.app | head -1)"
  SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
  check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
  check "the phone draws the pane card" poll 30 plog "card in .*: pane $PB"
  [ -n "${NO_REQUEST:-}" ] && check "the pane card shows B's latest reply" poll 30 plog "card in .*: pane $PB .* reply echo: watching the deploy"
  sleep 4
  SHOT="$SHOTS/suggestions-chat.png"
  [ -n "${NO_REQUEST:-}" ] && SHOT="$SHOTS/suggestions-card.png"
  xcrun simctl io "$UDID" screenshot "$SHOT" >/dev/null 2>&1
  echo "shot $SHOT"
  finish
  exit
fi

ios_ui_start SuggestionsUITests/testChipSendsReply WHEEL_PANE_B="$PB"
if step chips; then
  check "the phone draws the pane card" plog "card in .*: pane $PB"
  xcrun simctl io "$UDID" screenshot "$SHOTS/suggestions-chat.png" >/dev/null 2>&1
  ack chips
fi
if step tapped; then
  check "phone.log records the chip" poll 10 plog "suggestion chip: Yes, push it"
  sent() { $WHEEL --url "ws://127.0.0.1:$PORT/ws" --token-file "$INST/token" agent read "$PA" --json | jq -e '[.. | objects | select(.kind? == "user") | .text // empty] | any(test("Yes, push it"))' >/dev/null; }
  check "A received the chip as its next message" poll 20 sent
  sleep 3
  xcrun simctl io "$UDID" screenshot "$SHOTS/suggestions-sent.png" >/dev/null 2>&1
  ack tapped
fi
ios_ui_finish suggestions
finish
