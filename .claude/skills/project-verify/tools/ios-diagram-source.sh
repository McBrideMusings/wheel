#!/usr/bin/env bash
# § iPhone diagram source: a reply's drawn Mermaid flowchart swaps with its fence's text and back.
# DiagramSourceUITests taps the header button; shots in `$WHEEL_SHOTS`: `source-drawn.png`,
# `source-source.png`, `source-back.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null

ios_ui_start DiagramSourceUITests/testADiagramShowsItsSourceAndBack
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
# The fake agent's reply opens with "echo: ", so the fence needs a line before it.
w agent send "$PA" 'The plan:

```mermaid
flowchart LR
  A[Plan] --> B[Land]
```' >/dev/null
for name in drawn source back; do
  if step "$name"; then
    [ "$name" != source ] || check "the block shows its source" poll 10 plog "shows its source"
    sleep 2
    xcrun simctl io "$UDID" screenshot "$SHOTS/source-$name.png" >/dev/null 2>&1
    ack "$name"
  fi
done
ios_ui_finish source
finish
