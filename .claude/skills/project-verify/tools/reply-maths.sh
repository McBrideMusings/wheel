#!/usr/bin/env bash
# A Mac reply typesets $…$ and $$…$$, leaves money and a broken formula as written, and a
# drag-selection across the maths copies its source. Pass a folder to keep pictures.
T="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$T/../../../.." && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

mkdir -p "$SCR/work"
launch_app
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message 'Above.

Euler says $e^{i\pi}+1=0$ and $\frac{a}{b}$ sits in this line.

$$\sum_{i=1}^{n} i = \frac{n(n+1)}{2}$$

It costs $5 and $10.

$$\notacommand{x}$$

Below.' >/dev/null
app_post "/focus?space=$S" >/dev/null

is() { [ "$(st "$1")" = "$2" ]; }
shot() { [ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null; }
check "three formulas typeset" poll 20 is '[.chat_maths[][] | select(.drawn)] | length' 3
check "the broken one says why" is '[.chat_maths[][] | select(.drawn | not) | .error | length > 0] | any' true
check "money stays text" is '[.chat_texts[] | select(.text == "It costs $5 and $10.")] | length' 1
app_post "/window/snapshot?path=$SCR/frame.png" >/dev/null
shot maths

# Drag from the start of "Above." to past the end of "Below.".
read -r X1 Y1 X2 Y2 < <(st '[.chat_texts[] | select(.text == "echo: Above." or .text == "Below.")] | "\(.[0].at[0]) \(.[0].at[1]) \(.[1].at[0]) \(.[1].at[1])"')
app_post "/pane/click?x=$X1&y=$Y1&kind=down" >/dev/null
app_post "/pane/click?x=$(echo "$X2 + 200" | bc -l)&y=$Y2&kind=drag" >/dev/null
app_post "/pane/click?x=$(echo "$X2 + 200" | bc -l)&y=$Y2&kind=up" >/dev/null
sleep 1
shot maths-selected
copied="$(st .selected_text)"
has() { case "$copied" in *"$1"*) return 0 ;; *) echo "selected: $copied" >&2; return 1 ;; esac; }
check "an inline formula copies as written" has 'Euler says $e^{i\pi}+1=0$ and $\frac{a}{b}$ sits'
check "a block formula copies as written" has '$$\sum_{i=1}^{n} i = \frac{n(n+1)}{2}$$'
check "the money copies" has 'It costs $5 and $10.'
finish
