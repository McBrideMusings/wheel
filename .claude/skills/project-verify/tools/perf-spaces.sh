#!/usr/bin/env bash
# § Performance: what the spaces a window holds cost when the grid changes size. SPACES spaces
# (default 16), each an agent pane of REPLIES replies (default 40) and a terminal; the last one is
# on screen. Records four sidebar toggles (POST /sidebar?open=toggle, 0.8 s apart) and 2.5 s of
# window resize (POST /measure/sweep) with POST /metrics. Every POST passes quiet=1, so no
# state is built while the run is recorded. A hidden space must cost nothing: pane bodies and
# terminal resizes count the hidden spaces' work exactly; frames and duration show it as time.
# Then eight switches among the first four spaces (POST /spacetap, what a click on a sidebar row
# runs, 0.6 s apart, the sidebar open), recorded the same way, with each tap's time from the press
# to the end of the frame that shows the space (GPUI draws the selection, title and grid in one frame); BIG=<n> gives the second of those spaces n replies, so the switch draws a long transcript.
# Then the same eight switches through the title row's tabs (POST /title?id=tab-<space>, the tab's own press).
# The second space's transcript is scrolled to its top first (POST /pane/scroll) and must keep its
# place through every switch. The first two spaces also hold a browser pane: after the switches, the
# hidden one's native view must be hidden (so it sets no cursor over the shown space) and the shown one's not.
# Limits are in project-perf. WHEEL_SHOTS=<dir> keeps the table as perf-spaces.txt.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SPACES="${SPACES:-16}"
REPLIES="${REPLIES:-40}"
BIG="${BIG:-0}"
FIRST=()
AGENTS=()
MSG='## Reply N

Prose with `inline code`, a path apple/Mac/Sources/AppModel.swift:120, a missing one missing/fileN.swift:9 and **bold** text long enough to wrap across lines in a narrow pane.

```swift
let x = 1
```'

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
for s in $(seq 1 "$SPACES"); do
  mkdir -p "$SCR/proj$s"
  S="$(w space new --dir "$SCR/proj$s")"
  FIRST+=("$S")
  A="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
  AGENTS+=("$A")
  T="$(w pane split "$A" right)"
  w pane kind "$T" terminal >/dev/null
  # The first two spaces also hold a browser pane, a native view whose space is hidden most of the run.
  if [ "$s" -le 2 ]; then B="$(w pane split "$T" down)"; w pane kind "$B" browser --page about:blank >/dev/null; fi
  w pane start "$A" agent >/dev/null
  count="$REPLIES"
  if [ "$s" = 2 ] && [ "$BIG" -gt 0 ]; then count="$BIG"; fi
  for i in $(seq 1 "$count"); do w agent send "$A" "${MSG//N/$i}" >/dev/null; done
done

launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 30
app_post "/window/size?w=1400&h=900" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 8

app_post "/metrics?action=start" >/dev/null
for _ in 1 2 3 4; do app_post "/sidebar?open=toggle&quiet=1" >/dev/null; sleep 0.8; done
SIDEBAR="$(app_post "/metrics?action=stop")"
app_post "/metrics?action=start" >/dev/null
app_post "/measure/sweep" >/dev/null
RESIZE="$(app_post "/metrics?action=stop")"

# switches <n>...: what a click on each named space's sidebar row runs (POST /spacetap: the
# switch, timed from the press as a click is), 0.6 s apart, recorded.
switches() {
  app_post "/metrics?action=start" >/dev/null
  for n in "$@"; do app_post "/spacetap?space=${FIRST[$n]}&quiet=1" >/dev/null; sleep 0.6; done
  app_post "/metrics?action=stop"
}
# tabs <n>...: the same through a press on each named space's tab in the title row.
tabs() {
  app_post "/metrics?action=start" >/dev/null
  for n in "$@"; do app_post "/title?id=tab-${FIRST[$n]}&quiet=1" >/dev/null; sleep 0.6; done
  app_post "/metrics?action=stop"
}
# scrolled: the second space's transcript position, top row, offset into it and whether it follows the stream.
scrolled() { st -c --arg p "${AGENTS[1]}" '.panes[$p].scroll | [.top, (.offset | floor), .following]'; }
# A transcript scrolled back keeps its place: show the second space, scroll its transcript to the top.
app_post "/focus?space=${FIRST[1]}&quiet=1" >/dev/null; sleep 1
app_post "/pane/scroll?pane=${AGENTS[1]}&to=top" >/dev/null; sleep 1
SCROLLED="$(scrolled)"
check "the second space's transcript scrolls to its top ($SCROLLED)" test "$SCROLLED" = '[0,0,false]'
app_post "/focus?space=$S&quiet=1" >/dev/null; sleep 1
# A tap is a click on a sidebar row, so the sidebar shows for the idle recording and the switches.
app_post "/sidebar?open=true&quiet=1" >/dev/null; sleep 1
app_post "/metrics?action=start" >/dev/null; sleep 4; IDLE="$(app_post "/metrics?action=stop")"
FIRSTVISIT="$(switches 0 1 2 3)"
SWITCH="$(switches 0 1 2 3 0 1 2 3)"
# The title row holds no tabs while the sidebar shows, so the tab presses run with it closed.
app_post "/sidebar?open=false&quiet=1" >/dev/null; sleep 1
TABS="$(tabs 0 1 2 3 0 1 2 3)"
app_post "/focus?space=${FIRST[1]}&quiet=1" >/dev/null; sleep 1
AFTER="$(scrolled)"
# A hidden space's native views stay hidden after the switches, so none sets the cursor over the space on screen.
NATIVE="$(st -c --arg s "${FIRST[1]}" '[.panes | to_entries[] | select(.value.kind == "browser") | {shown: (.value.space == $s), hidden: .value.bridge.hidden}] | group_by(.shown) | map({shown: .[0].shown, hidden: (map(.hidden) | unique)})')"
# The panes of a hidden space whose body drew in a recording: a body redraws when its pane's size
# changes, so the shown space's panes redraw as the grid moves, and no other pane may.
SHOWN_PANES="$(st -c --arg s "$S" '[.spaces[] | select(.id == $s) | .panes[]]')"
hidden_bodies() { jq -r --argjson shown "$SHOWN_PANES" '[.bodies | keys[] | select(. as $p | $shown | index($p) | not)] | join(" ")' <<<"$1"; }

SB="$(hidden_bodies "$SIDEBAR")"; RB="$(hidden_bodies "$RESIZE")"
field() { jq -r "$2" <<<"$1"; }
row() { printf '%-34s %14s %14s\n' "$1" "$(field "$SIDEBAR" "$2")" "$(field "$RESIZE" "$2")"; }
TABLE="$(
  echo "perf spaces: $SPACES spaces, each an agent pane of $REPLIES replies and a terminal"
  printf '%-34s %14s %14s\n' "" "4 sidebar" "resize"
  row "recorded (ms)" '.duration_ms | floor'
  row "frames" .frames
  row "frame time mean (ms)" '.frame_ms.mean * 10 | floor / 10'
  row "frames over 34 ms" .frame_ms.over_34ms
  row "pane body evaluations" .bodies_total
  row "termResize frames to wheeld" .term_resizes
)"
echo "$TABLE"
if [ -n "${WHEEL_SHOTS:-}" ]; then mkdir -p "$WHEEL_SHOTS"; echo "$TABLE" >"$WHEEL_SHOTS/perf-spaces.txt"; fi

SWITCH_LIMIT=50
if [ "$BIG" -gt 0 ]; then SWITCH_LIMIT=100; fi
echo "idle 4 s: worst frame $(field "$IDLE" .frame_ms.max) ms, $(field "$IDLE" .frames) frames"
echo "first visit of four spaces: worst frame $(field "$FIRSTVISIT" .frame_ms.max) ms, $(field "$FIRSTVISIT" .term_resizes) termResizes"
echo "eight switches among the first four spaces: worst frame $(field "$SWITCH" .frame_ms.max) ms, $(field "$SWITCH" .frames) frames, mean $(field "$SWITCH" .frame_ms.mean) ms, p95 $(field "$SWITCH" .frame_ms.p95) ms, $(field "$SWITCH" .bodies_total) pane bodies, $(field "$SWITCH" .term_resizes) termResizes"
echo "  main thread CPU: $(field "$SWITCH" .main_cpu_ms) ms for eight switches; idle 4 s: $(field "$IDLE" .main_cpu_ms) ms"
echo "  frames over 34 ms (end ms:length): $(field "$SWITCH" '[.long_frames[] | "\(.at_ms | floor):\(.ms | floor)"] | join(" ")')"
echo "  per tap, press to the end of the frame that shows the space (ms): $(field "$SWITCH" '[.switches[] | .press_to_frame_ms | tostring] | join(" ")')"
check "eight taps: each switches the space" test "$(field "$SWITCH" '.switches | length')" -eq 8
check "eight taps: the space draws within 17 ms of the press" test "$(field "$SWITCH" '[.switches[].press_to_frame_ms] | max')" -le 17
check "eight space switches: no frame over $SWITCH_LIMIT ms" test "$(field "$SWITCH" '.frame_ms.max | floor')" -le "$SWITCH_LIMIT"
echo "eight tab presses: worst frame $(field "$TABS" .frame_ms.max) ms, $(field "$TABS" .frames) frames, press to frame (ms): $(field "$TABS" '[.switches[] | .press_to_frame_ms | tostring] | join(" ")')"
check "eight tab presses: each switches the space" test "$(field "$TABS" '.switches | length')" -eq 8
check "eight tab presses: the space draws within 17 ms of the press" test "$(field "$TABS" '[.switches[].press_to_frame_ms] | max')" -le 17
check "eight tab presses: no frame over $SWITCH_LIMIT ms" test "$(field "$TABS" '.frame_ms.max | floor')" -le "$SWITCH_LIMIT"
check "a transcript scrolled to its top keeps its place through sixteen switches ($SCROLLED, then $AFTER)" test "$AFTER" = "$SCROLLED"
check "after the switches, every hidden space's native view is hidden and the shown one is not ($NATIVE)" test "$NATIVE" = '[{"shown":false,"hidden":[true]},{"shown":true,"hidden":[false]}]'
check "four sidebar toggles draw no hidden pane's body (${SB:-none} did)" test -z "$SB"
check "four sidebar toggles resize only the terminal on screen (at most 8)" test "$(field "$SIDEBAR" .term_resizes)" -le 8
check "four sidebar toggles finish within 5 s" test "$(field "$SIDEBAR" '.duration_ms | floor')" -le 5000
check "a window resize draws no hidden pane's body (${RB:-none} did)" test -z "$RB"
finish
