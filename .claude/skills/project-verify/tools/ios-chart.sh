#!/usr/bin/env bash
# § iPhone chart blocks: one agent reply per mark, and one block that is not drawn. ChartMarksUITests
# reads each chart's accessibility labels; the phone logs `chart in <agent>: <marks>, <n> rows` and
# `chart in <agent> could not draw: <reason>` to phone.log. A shot per chart in `$WHEEL_SHOTS`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/chart-specs.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/work"
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null
w pane focus "$P" >/dev/null

ios_ui_start ChartMarksUITests/testEveryMarkIsDrawnAndSpoken WHEEL_CHARTS="$(IFS=,; echo "${names[*]}")"
check "the phone pairs" poll 600 plog "connected to wss://127.0.0.1:$RPORT/ws"
if step ready; then
  ack ready
  for i in "${!names[@]}"; do
    name="${names[$i]}"
    block="$(jq -c --arg d "chart $name" '. + {description: $d}' <<<"${specs[$i]}")"
    w agent send "$P" "$(printf '%s:\n\n```chart\n%s\n```' "$name" "$block")" --timeout 30 >/dev/null
    step "$name" || break
    if [ "$name" = undrawn ]; then
      check "undrawn logs its reason" poll 10 plog 'could not draw: mark "geoshape" is not drawn'
    fi
    sleep 1
    xcrun simctl io "$UDID" screenshot "$SHOTS/chart-$name.png" >/dev/null 2>&1
    ack "$name"
  done
fi
cp "$SYNC/tree.txt" "$SHOTS/chart-tree.txt" 2>/dev/null
ios_ui_finish chart
finish
