#!/usr/bin/env bash
# § Performance, "heavy space": the first show of a space that holds many panes, and each switch back to it.
# A light space and a heavy one (AGENTS agent panes of REPLIES replies each, TERMS terminals each holding LINES
# lines of output, in one grid), the light one on screen. Records the first switch to the heavy space and then
# eight switches between the two (POST /spacetap, timed from the press to the end of the frame that shows the
# space, as a click on a sidebar row is). Limits are in project-perf.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

AGENTS_N="${AGENTS_N:-4}"
TERMS="${TERMS:-3}"
PLUGINS="${PLUGINS:-3}"
BROWSERS="${BROWSERS:-4}"
REPLIES="${REPLIES:-120}"
LINES_OUT="${LINES_OUT:-20000}"
MSG='## Reply N

Prose with `inline code`, a path apple/Mac/Sources/AppModel.swift:120, a missing one missing/fileN.swift:9 and **bold** text long enough to wrap across lines in a narrow pane.

```swift
let x = 1
```

| a | b |
| - | - |
| 1 | 2 |'

use_fake_agent
mkdir -p "$INST/plugins"; ln -sfn "$REPO/tools/fixtures/plugins/rows" "$INST/plugins/rows"
start_daemon --state-file "$SCR/heavy.json"
mkdir -p "$SCR/light" "$SCR/heavy"
LIGHT="$(w space new --dir "$SCR/light")"
HEAVY="$(w space new --dir "$SCR/heavy")"
FIRST_PANE="$(w space ls | jq -r --arg s "$HEAVY" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
LAST="$FIRST_PANE"
PANES=("$FIRST_PANE")
for i in $(seq 2 $((AGENTS_N + TERMS + PLUGINS + BROWSERS))); do
  dir=right; [ $((i % 2)) -eq 0 ] && dir=down
  LAST="$(w pane split "$LAST" "$dir")"
  PANES+=("$LAST")
done
for i in $(seq 0 $((AGENTS_N - 1))); do
  A="${PANES[$i]}"
  w pane start "$A" agent >/dev/null
  for r in $(seq 1 "$REPLIES"); do w agent send "$A" "${MSG//N/$r}" >/dev/null; done
done
for i in $(seq "$AGENTS_N" $((AGENTS_N + TERMS - 1))); do
  T="${PANES[$i]}"
  w pane kind "$T" terminal >/dev/null
done
for i in $(seq "$((AGENTS_N + TERMS))" $((AGENTS_N + TERMS + PLUGINS - 1))); do
  [ "$PLUGINS" -gt 0 ] && w pane kind "${PANES[$i]}" plugin --plugin rows --plugin-pane rows >/dev/null
done
for i in $(seq "$((AGENTS_N + TERMS + PLUGINS))" $((AGENTS_N + TERMS + PLUGINS + BROWSERS - 1))); do
  [ "$BROWSERS" -gt 0 ] && w pane kind "${PANES[$i]}" browser --page about:blank >/dev/null
done
# An artifact pane in the heavy space: its view made ahead must use that space's folder, or the switch makes it again.
w artifact new heavy-page --space "$HEAVY" >/dev/null
WEB="$(w pane split "$FIRST_PANE" down)"
w pane kind "$WEB" web --artifact heavy-page >/dev/null
launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 30
app_post "/window/size?w=1600&h=1000" >/dev/null
app_post "/focus?space=$LIGHT&quiet=1" >/dev/null
sleep 3
# Terminals print their lines once they exist (a pane's program starts with the pane).
for i in $(seq "$AGENTS_N" $((AGENTS_N + TERMS - 1))); do
  w term send "${PANES[$i]}" "seq 1 $LINES_OUT; echo done-$i" >/dev/null 2>&1 || w pane send "${PANES[$i]}" "seq 1 $LINES_OUT" >/dev/null 2>&1 || true
done
sleep 5

# Idle now, the app makes the browser views of the space it has not shown, one at a time.
opened() { grep -ch "native $1 view opened" "$APP_HOME"/Library/Logs/*/mac-app/spool.jsonl 2>/dev/null | awk '{n+=$1} END {print n+0}'; }
made() { opened browser; }
webmade() { opened web; }
for _ in $(seq 1 60); do [ "$(webmade)" -ge 1 ] && break; sleep 0.5; done
check "idle, the app makes the artifact pane's view before the space is shown ($(webmade))" test "$(webmade)" -eq 1
if [ "$BROWSERS" -gt 0 ]; then
  for _ in $(seq 1 60); do [ "$(made)" -ge "$BROWSERS" ] && break; sleep 0.5; done
  MADE="$(made)"
  check "idle, the app makes every browser view before the space is shown ($MADE of $BROWSERS)" test "$MADE" -eq "$BROWSERS"
fi

hop() { # hop <space>...: taps, recorded
  app_post "/metrics?action=start" >/dev/null
  for s in "$@"; do app_post "/spacetap?space=$s&quiet=1" >/dev/null; sleep 1.2; done
  app_post "/metrics?action=stop"
}
# What exists before the first switch: the switches must add nothing to it.
BEFORE="$(made)"; WEBBEFORE="$(webmade)"
app_post "/sidebar?open=true&quiet=1" >/dev/null; sleep 1
app_post "/metrics?action=start" >/dev/null
app_post "/spacetap?space=$HEAVY&quiet=1" >/dev/null
# A request naming the last browser pane, sent at once, finds its view made.
LASTPANE="${PANES[$((AGENTS_N + TERMS + PLUGINS + BROWSERS - 1))]}"
if [ "$BROWSERS" -gt 0 ]; then
  EVAL="$(curl -s -H "Authorization: Bearer $(TOKEN)" -X POST "http://127.0.0.1:$DEBUG_PORT/web/eval" -d "{\"pane\":\"$LASTPANE\",\"js\":\"1+1\"}" 2>&1 | head -c 200)"
fi
sleep 1.2
FIRST="$(app_post "/metrics?action=stop")"
[ "$BROWSERS" -gt 0 ] && check "a web eval on the last browser pane, sent at the switch, finds its view ($EVAL)" test "$EVAL" = '{"result":2}'
BACK="$(hop "$LIGHT")"
SWITCH="$(hop "$HEAVY" "$LIGHT" "$HEAVY" "$LIGHT" "$HEAVY" "$LIGHT" "$HEAVY" "$LIGHT")"
field() { jq -r "$2" <<<"$1"; }
[ "$BROWSERS" -gt 0 ] && check "no switch makes a browser view ($BEFORE before, $(made) after)" test "$(made)" -eq "$BEFORE"
check "no switch makes the artifact view ($WEBBEFORE before, $(webmade) after)" test "$(webmade)" -eq "$WEBBEFORE"
echo "heavy space: $AGENTS_N agent panes of $REPLIES replies, $TERMS terminals of $LINES_OUT lines"
echo "first show: press to frame $(field "$FIRST" '[.switches[].press_to_frame_ms] | join(" ")') ms, worst frame $(field "$FIRST" .frame_ms.max) ms"
echo "back to the light space: press to frame $(field "$BACK" '[.switches[].press_to_frame_ms] | join(" ")') ms"
echo "eight switches: press to frame (ms): $(field "$SWITCH" '[.switches[] | .press_to_frame_ms | tostring] | join(" ")'); worst frame $(field "$SWITCH" .frame_ms.max) ms"
echo "app log slow lines:"; grep -h "slow frame\|slow switch\|native .* view opened" "$APP_HOME"/Library/Logs/*/mac-app/spool.jsonl 2>/dev/null | cut -c1-400 | head -${LOG_LINES:-20}
check "the first show of the heavy space draws within 100 ms of the press" test "$(field "$FIRST" '[.switches[].press_to_frame_ms] | max')" -le 100
check "the first show's worst frame is under 100 ms" test "$(field "$FIRST" '.frame_ms.max | floor')" -le 100
check "eight switches: each draws within 100 ms of the press" test "$(field "$SWITCH" '[.switches[].press_to_frame_ms] | max')" -le 100
finish
