#!/usr/bin/env bash
# A drawn diagram in a Mac reply swaps with its source and back, and a drag-selection across a
# diagram and a picture copies both sources. Pass a folder to keep pictures.
T="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$T/../../../.." && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

mkdir -p "$SCR/work"
cp "$(find "$REPO/apple" -name '*.png' -size +1k -size -100k | head -1)" "$SCR/work/pic.png"
launch_app
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message 'Above.

```mermaid
flowchart LR
  A[Plan] --> B[Land]
```

![pic](./pic.png)

Below.' >/dev/null
app_post "/focus?space=$S" >/dev/null

is() { [ "$(st "$1")" = "$2" ]; }
entry='[.chat_diagrams[][] | select(.drawn)][0]'
check "the diagram draws with its toggle" poll 20 is "$entry | (.toggle != null) and (.source == false)" true
check "the picture draws" poll 20 is '[.chat_images[][] | select(.drawn)] | length > 0' true
shot() { [ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null; }
press() {
  read -r X Y < <(st "$entry.toggle | \"\\(.[0]) \\(.[1])\"")
  app_post "/pane/click?x=$X&y=$Y" >/dev/null
  sleep 1
  app_post "/window/snapshot?path=$SCR/frame.png" >/dev/null
}
press
check "the toggle shows the source" is "$entry.source" true
shot source-shown
press
check "and draws the diagram again" is "$entry.source" false

# Drag from the start of "Above." to past the end of "Below.".
app_post "/window/snapshot?path=$SCR/frame.png" >/dev/null
read -r X1 Y1 X2 Y2 < <(st '[.chat_texts[] | select(.text == "echo: Above." or .text == "Below.")] | "\(.[0].at[0]) \(.[0].at[1]) \(.[1].at[0]) \(.[1].at[1])"')
app_post "/pane/click?x=$X1&y=$Y1&kind=down" >/dev/null
app_post "/pane/click?x=$(echo "$X2 + 200" | bc -l)&y=$Y2&kind=drag" >/dev/null
app_post "/pane/click?x=$(echo "$X2 + 200" | bc -l)&y=$Y2&kind=up" >/dev/null
sleep 1
shot source-selected
copied="$(st .selected_text)"
has() { case "$copied" in *"$1"*) return 0 ;; *) echo "selected: $copied" >&2; return 1 ;; esac; }
check "the selection holds the text above" has "Above."
check "the diagram's source" has "flowchart LR"
check "the picture's source" has "./pic.png"
check "and the text below" has "Below."

# A diagram with no text after it is still selected, by dragging past its end.
w agent send "$P" 'Tail.

```mermaid
flowchart LR
  C[Tail] --> D[End]
```' >/dev/null
check "the second reply draws" poll 20 is '[.chat_texts[] | select(.text == "echo: Tail.")] | length' 1
app_post "/window/snapshot?path=$SCR/frame.png" >/dev/null
read -r X1 Y1 < <(st '[.chat_texts[] | select(.text == "echo: Tail.")][0].at | "\(.[0]) \(.[1])"')
app_post "/pane/click?x=$X1&y=$Y1&kind=down" >/dev/null
app_post "/pane/click?x=$(echo "$X1 + 300" | bc -l)&y=$(echo "$Y1 + 170" | bc -l)&kind=drag" >/dev/null
app_post "/pane/click?x=$(echo "$X1 + 300" | bc -l)&y=$(echo "$Y1 + 170" | bc -l)&kind=up" >/dev/null
sleep 1
shot source-tail
copied="$(st .selected_text)"
check "a last diagram is copied too" has "C[Tail]"
finish
