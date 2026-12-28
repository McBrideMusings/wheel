#!/usr/bin/env bash
# § iPhone step list (wheel-e916.28): an agent at work on step 4 of 6 (`wheel agent steps`). StepsUITests,
# with real taps, checks the folded box above the composer, every step after a tap, the last step alone
# once this script finishes the list, nothing after the next message, and 4 points between the steps and the
# tasks box, over running tasks and over finished subagents. Shots in `$WHEEL_SHOTS`:
# `steps-{folded,open,done,gone,running,ended}.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone (project-verify § iPhone home). Run
# with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent --message "hello" >/dev/null
w agent wait "$PA" --timeout 20 >/dev/null
w agent send "$PA" "work slowly 900" >/dev/null 2>&1 &
SEND=$!
sleep 1
w agent steps --agent "$PA" --at 4 "Read how the strip is drawn" "Write the shared rules" "Add the command" "Draw it on the Mac" "Draw it on the iPhone" "Run the checks" >/dev/null
w pane focus "$PA" >/dev/null

shot() { sleep 1; xcrun simctl io "$UDID" screenshot "$SHOTS/steps-$1.png" >/dev/null 2>&1; }
ios_ui_start StepsUITests/testStepsOpenFinishAndLeave
if step folded; then shot folded; ack folded; fi
if step open; then
  shot open
  check "phone.log records the list opened" plog "steps: opened, 3 of 6 done"
  w agent steps --agent "$PA" --done >/dev/null
  ack open
fi
if step done; then
  shot done
  w agent cancel "$PA" >/dev/null
  wait "$SEND" 2>/dev/null
  w agent send "$PA" "hello again" >/dev/null
  ack done
fi
if step gone; then
  shot gone
  w agent wait "$PA" --timeout 20 >/dev/null
  w agent send "$PA" "start background" >/dev/null
  w agent steps --agent "$PA" --at 2 "Read how the strip is drawn" "Write the shared rules" "Add the command" >/dev/null
  ack gone
fi
if step running; then shot running; w agent send "$PA" "end background" >/dev/null; ack running; fi
if step ended; then shot ended; ack ended; fi
ios_ui_finish steps
