#!/usr/bin/env bash
# § Performance: what a window resize costs when the panes on screen are chats of long turns. One
# space of two agent panes side by side, each holding TURNS long turns (default 24: a heading,
# PARAS paragraphs of wrapping prose (default 12), a list, a code block and a table), echoed back by
# the fake agent, so every row wraps again on every width. Records 2.5 s of window resize (POST
# /measure/sweep, 300 pt either side of 1400) with POST /metrics, quiet=1, and fails on long frames.
# Limits are in project-perf. WHEEL_SHOTS=<dir> keeps the table as perf-longchat.txt.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

TURNS="${TURNS:-24}"
PARAS="${PARAS:-12}"
PROSE='Prose with `inline code`, a path apple/Mac/Sources/AppModel.swift:120, a missing one missing/fileN.swift:9, a link https://example.com/a/b and **bold** text, long enough that it wraps across several lines in a pane half a window wide and wraps again at every width the resize passes through.'
BODY=""
for _ in $(seq 1 "$PARAS"); do BODY+="$PROSE"$'\n\n'; done
MSG="## Turn N

$BODY- an item with \`code\`
- an item with a link https://example.com/c/d

\`\`\`swift
let x = 1
print(x + 2)
\`\`\`

| a | b |
|---|---|
| 1 | 2 |"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
A="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
B="$(w pane split "$A" right)"
for p in "$A" "$B"; do
  w pane start "$p" agent >/dev/null
  for i in $(seq 1 "$TURNS"); do w agent send "$p" "${MSG//N/$i}" >/dev/null; done
done

launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 30
app_post "/window/size?w=1400&h=900" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
for p in "$A" "$B"; do
  check "pane $p holds every turn and its echo" wait_st ".panes[\"$p\"].rows >= $((TURNS * 2))" 60
done
sleep 4

app_post "/metrics?action=start" >/dev/null
STEPS="$(app_post "/measure/sweep" | jq -r .frames)"
RESIZE="$(app_post "/metrics?action=stop")"

field() { jq -r "$2" <<<"$1"; }
TABLE="$(
  echo "perf longchat: two agent panes of $TURNS turns ($PARAS paragraphs each) and their echoes, 2.5 s of window resize"
  printf '%-30s %12s\n' "recorded (ms)" "$(field "$RESIZE" '.duration_ms | floor')"
  printf '%-30s %12s\n' "frames" "$(field "$RESIZE" .frames)"
  printf '%-30s %12s\n' "frame time mean (ms)" "$(field "$RESIZE" '.frame_ms.mean * 10 | floor / 10')"
  printf '%-30s %12s\n' "frame time p95 (ms)" "$(field "$RESIZE" '.frame_ms.p95 * 10 | floor / 10')"
  printf '%-30s %12s\n' "frame time max (ms)" "$(field "$RESIZE" '.frame_ms.max * 10 | floor / 10')"
  printf '%-30s %12s\n' "frames over 17 ms" "$(field "$RESIZE" .frame_ms.over_17ms)"
  printf '%-30s %12s\n' "frames over 34 ms" "$(field "$RESIZE" .frame_ms.over_34ms)"
  printf '%-30s %12s\n' "pane body evaluations" "$(field "$RESIZE" .bodies_total)"
  printf '%-30s %12s\n' "main thread CPU (ms)" "$(field "$RESIZE" .main_cpu_ms)"
)"
echo "$TABLE"
if [ -n "${WHEEL_SHOTS:-}" ]; then mkdir -p "$WHEEL_SHOTS"; echo "$TABLE" >"$WHEEL_SHOTS/perf-longchat.txt"; fi

check "the resize drew frames (over 30)" test "$(field "$RESIZE" .frames)" -gt 30
# A frame that draws no transcript is cheap, so each chat must have drawn its conversation again at most of the widths.
for p in "$A" "$B"; do
  check "pane $p redrew its transcript at most of the resize's $STEPS widths" test "$(field "$RESIZE" ".conversations[\"$p\"] // 0")" -gt "$((STEPS / 2))"
done
check "a long-chat window resize keeps frames under 34 ms (at most 10 over)" test "$(field "$RESIZE" .frame_ms.over_34ms)" -le 10
check "a long-chat window resize: p95 frame under 17 ms" test "$(field "$RESIZE" '.frame_ms.p95 | floor')" -lt 17
finish
