#!/usr/bin/env bash
# § Performance: what one busy chat costs the chats beside it. One space of PANES agent panes (default 3),
# REPLIES replies each (default 20), and HIDDEN more spaces of one agent pane each (default 12). Types ten
# characters a second into the first pane for TYPE_SECS, then sends it TURNS messages, then leaves it alone,
# each recorded with POST /metrics, whose `bodies` counts the panes that drew their body. Then the changes that
# must reach a chat beside the one they happen in: an agent another chat holds a card for replies and asks for
# permission, that agent's pane is renamed, and a chat setting changes. Every POST takes quiet=1.
# Limits are in project-perf. PROFILE=<file> samples the app's main thread over the typing and the replies.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
PANES="${PANES:-3}"; REPLIES="${REPLIES:-20}"; HIDDEN="${HIDDEN:-12}"; TYPE_SECS="${TYPE_SECS:-8}"; TURNS="${TURNS:-6}"
MSG='## Reply N

Prose with `inline code`, a path apple/Mac/Sources/AppModel.swift:120, a missing one missing/fileN.swift:9 and **bold** text long enough to wrap across lines in a narrow pane.

```swift
let x = 1
```'
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
first() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
fill() { w pane start "$1" agent >/dev/null; for i in $(seq 1 "$REPLIES"); do w agent send "$1" "${MSG//N/$i}" >/dev/null; done; }
mkdir -p "$SCR/proj"; S="$(w space new --dir "$SCR/proj")"; A="$(first "$S")"; P=("$A"); last="$A"
for _ in $(seq 2 "$PANES"); do last="$(w pane split "$last" right)"; P+=("$last"); done
ALL=("${P[@]}")
for h in $(seq 1 "$HIDDEN"); do mkdir -p "$SCR/h$h"; ALL+=("$(first "$(w space new --dir "$SCR/h$h")")"); done
# Filled eight at a time: each agent is its own process.
JOBS=()
for p in "${ALL[@]}"; do
  fill "$p" & JOBS+=($!)
  if [ "${#JOBS[@]}" -ge 8 ]; then wait "${JOBS[@]}"; JOBS=(); fi
done
[ "${#JOBS[@]}" -gt 0 ] && wait "${JOBS[@]}"
launch_app
check "the app connects" wait_st '.connection == "connected"' 30
app_post "/window/size?w=1800&h=1000" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 5
AG="$(st --arg p "$A" '.panes[$p].agent')"
[ -n "${PROFILE:-}" ] && (sample "$(app_pid)" "$((TYPE_SECS + TURNS + 2))" -file "$PROFILE" >/dev/null 2>&1) &

record() { app_post "/metrics?action=start" >/dev/null; }
stop() { app_post "/metrics?action=stop"; }
report() { jq -c --arg n "$1" '{what:$n, frames, bodies, conversations, cpu_ms:(.main_cpu_ms | floor), frame_ms}' <<<"$2"; }
drew() { jq -r --arg p "$2" '.bodies[$p] // 0' <<<"$1"; }
# How often a chat drew its conversation, which its message box draws apart from.
talked() { jq -r --arg p "$2" '.conversations[$p] // 0' <<<"$1"; }
# The most either half of any chat beside the first drew.
beside() { jq -r --arg p "$A" '[.bodies, .conversations | to_entries[] | select(.key != $p) | .value] | max // 0' <<<"$1"; }

record; app_post "/agent/typing?agent=$AG&chars=$((TYPE_SECS * 10))&per_second=10&quiet=1" >/dev/null; sleep $((TYPE_SECS + 1)); TYPED="$(stop)"
report typing "$TYPED"
record; for i in $(seq 1 "$TURNS"); do w agent send "$A" "${MSG//N/x$i}" >/dev/null; sleep 0.8; done; REPLIED="$(stop)"
report replies "$REPLIED"
sleep 1; record; sleep 5; IDLE="$(stop)"
report idle "$IDLE"
check "typing draws the chat typed into ($(drew "$TYPED" "$A"))" test "$(drew "$TYPED" "$A")" -ge $((TYPE_SECS * 5))
check "typing draws the conversation above it at most 5 times ($(talked "$TYPED" "$A"))" test "$(talked "$TYPED" "$A")" -le 5
check "a reply draws the chat it is in ($(talked "$REPLIED" "$A"))" test "$(talked "$REPLIED" "$A")" -ge "$TURNS"

check "typing draws each chat beside it at most 5 times ($(beside "$TYPED"))" test "$(beside "$TYPED")" -le 5
check "$TURNS replies draw each chat beside them at most $((TURNS * 8)) times ($(beside "$REPLIED"))" test "$(beside "$REPLIED")" -le $((TURNS * 8))

# The first chat holds a card for the second pane, so it shows that agent's name, last reply and request.
B="${P[1]}"
w agent card --agent "$A" --pane "$B" >/dev/null; sleep 2
# reaches <what> <pane...>: every pane named drew its conversation in the recording just stopped.
reaches() {
  local what="$1" got p; shift; got="$(stop)"
  for p in "$@"; do check "$what draws $p ($(talked "$got" "$p"))" test "$(talked "$got" "$p")" -ge 1; done
}
record; w agent send "$B" "hello from beside" >/dev/null; sleep 1; reaches "a reply of the agent its card names" "$A" "$B"
record; w pane rename "$B" "renamed beside" >/dev/null; sleep 1; reaches "a new name of the pane its card names" "$A"
record; (w agent send "$B" "permission described" >/dev/null 2>&1 &); sleep 2; reaches "a request of the agent its card names" "$A" "$B"
record; (unset WHEEL_PANE WHEEL_SPACE; w config set chat.font.size 17 --machine >/dev/null); sleep 1; reaches "a chat setting" "${P[@]}"
finish
