#!/usr/bin/env bash
# Fails against the GPUI Mac app until wheel-9yu6.9 adds the debug routes it drives.
# § Performance: what the spaces a window holds cost when the grid changes size. SPACES spaces
# (default 16), each an agent pane of REPLIES replies (default 40) and a terminal; the last one is
# on screen. Records four sidebar toggles (POST /sidebar?open=toggle, 0.8 s apart) and 2.5 s of
# window resize (POST /windows?action=sweep) with POST /metrics. Every POST passes quiet=1, so no
# state is built while the run is recorded. A hidden space must cost nothing: pane bodies and
# terminal resizes count the hidden spaces' work exactly; frames and duration show it as time.
# Then eight switches among the first four spaces (POST /spacetap, what a click on a sidebar row
# runs, 0.6 s apart), recorded the same way, with each tap's time from the press to
# the frame that moves the selection and title and to the frame after the grid shows the space; BIG=<n> gives the second of those spaces n replies, so the switch draws a long transcript.
# Limits are in project-perf. WHEEL_SHOTS=<dir> keeps the table as perf-spaces.txt.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SPACES="${SPACES:-16}"
REPLIES="${REPLIES:-40}"
BIG="${BIG:-0}"
FIRST=()
MSG='## Reply N

Prose with `inline code`, a path apple/Mac/Sources/AppModel.swift:120, a missing one missing/fileN.swift:9 and **bold** text long enough to wrap across lines in a narrow pane.

```swift
let x = 1
```'

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
for s in $(seq 1 "$SPACES"); do
  mkdir -p "$SCR/proj$s"
  S="$(w space new "$SCR/proj$s")"
  FIRST+=("$S")
  A="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
  T="$(w pane split "$A" right)"
  w pane kind "$T" terminal >/dev/null
  w pane start "$A" agent >/dev/null
  count="$REPLIES"
  if [ "$s" = 2 ] && [ "$BIG" -gt 0 ]; then count="$BIG"; fi
  for i in $(seq 1 "$count"); do w agent send "$A" "${MSG//N/$i}" >/dev/null; done
done

launch_app
check "the app connects" wait_st '.connection == "connected" and (.windows | length) == 1' 30
WIN="$(st '.windows[0].id')"
app_post "/windows?action=frame&window=$WIN&x=40&y=100&w=1400&h=900&quiet=1" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
app_post "/window/front?quiet=1" >/dev/null
sleep 8

app_post "/metrics?action=start" >/dev/null
for _ in 1 2 3 4; do app_post "/sidebar?open=toggle&quiet=1" >/dev/null; sleep 0.8; done
SIDEBAR="$(app_post "/metrics?action=stop")"
app_post "/metrics?action=start" >/dev/null
app_post "/windows?action=sweep&window=$WIN&quiet=1" >/dev/null
sleep 2.9
RESIZE="$(app_post "/metrics?action=stop")"

# switches <n>...: what a click on each named space's sidebar row runs (POST /spacetap: the
# switch, timed from the press as a click is), 0.6 s apart, recorded.
switches() {
  app_post "/metrics?action=start" >/dev/null
  for n in "$@"; do app_post "/spacetap?space=${FIRST[$n]}&quiet=1" >/dev/null; sleep 0.6; done
  app_post "/metrics?action=stop"
}
app_post "/metrics?action=start" >/dev/null; sleep 4; IDLE="$(app_post "/metrics?action=stop")"
FIRSTVISIT="$(switches 0 1 2 3)"
SWITCH="$(switches 0 1 2 3 0 1 2 3)"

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
echo "  switches at (ms): $(field "$SWITCH" '[.commits_ms[] | floor | tostring] | join(" ")')"
echo "  frames over 34 ms (end ms:length): $(field "$SWITCH" '[.long_frames[] | "\(.at_ms | floor):\(.ms | floor)"] | join(" ")')"
echo "  main thread awake over 16 ms (end ms:length): $(field "$SWITCH" '[.busy[] | "\(.at_ms | floor):\(.ms | floor)"] | join(" ")')"
echo "  per tap, press to the selection's frame / the grid's frame (ms): $(field "$SWITCH" '[.switches[] | "\(.press_to_frame_ms)/\(.press_to_grid_ms)"] | join(" ")')"
check "eight taps: each switches the space" test "$(field "$SWITCH" '.switches | length')" -eq 8
check "eight taps: the selection and title draw within 17 ms of the press" test "$(field "$SWITCH" '[.switches[].press_to_frame_ms] | max')" -le 17
check "eight space switches: no frame over $SWITCH_LIMIT ms" test "$(field "$SWITCH" '.frame_ms.max | floor')" -le "$SWITCH_LIMIT"
check "four sidebar toggles re-run no hidden pane (at most 4 bodies)" test "$(field "$SIDEBAR" .bodies_total)" -le 4
check "four sidebar toggles resize only the terminal on screen (at most 8)" test "$(field "$SIDEBAR" .term_resizes)" -le 8
check "four sidebar toggles finish within 5 s" test "$(field "$SIDEBAR" '.duration_ms | floor')" -le 5000
check "a window resize re-runs no hidden pane (at most 4 bodies)" test "$(field "$RESIZE" .bodies_total)" -le 4
finish
