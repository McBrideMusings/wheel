#!/usr/bin/env bash
# § Chat blocks: a reply with the five GitHub alerts, task boxes, a lettered option and picture
# paths on their own lines. Pressing a box or an option fills the composer and sends nothing.
# Saves the transcript's picture to WHEEL_SHOTS (`chat-marks.png`) to be looked at.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

mkdir -p "$SCR/work"
cp "$REPO/apple/iOS/Sources/Assets.xcassets/AppIcon.appiconset/"*.png "$SCR/work/pic.png" 2>/dev/null || cp "$(find "$REPO" -name '*.png' -size +1k -size -200k -not -path '*/target/*' | head -1)" "$SCR/work/pic.png"
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
MSG="> [!NOTE]
> A note.

> [!TIP]
> A tip.

> [!IMPORTANT]
> Restart **now**.

> [!WARNING]
> A warning.

> [!CAUTION]
> A caution.

- [ ] Ship it
- [x] Built it

**7A. Keep it**

\`$SCR/work/pic.png\`"
w pane start "$P" agent --message "$MSG" >/dev/null
app_post "/focus?space=$S" >/dev/null
AG="$(w space ls | jq -r --arg p "$P" '[.spaces[].root | .. | select(.id? == $p)][0].agent')"
press() { app_post "/link?agent=$AG&label=$(jq -rn --arg l "$1" '$l|@uri')&do=click" >/dev/null; }
draft() { [ "$(st --arg p "$P" '.panes[$p].draft')" = "$1" ]; }
drawn() { app_get /state | grep -q "$1"; }

check "the reply draws its box as a link" poll 20 press "☐"
check "ticking the box puts its line in the composer" poll 5 draft "[x] Ship it"
rows="$(st --arg p "$P" '.panes[$p].rows')"
press "7A. Keep it"
check "the composer holds the line and the key" poll 5 draft "[x] Ship it
7A"
check "the ticked box draws ticked and unticks" poll 5 press "☑"
check "unticking removes its line" poll 5 draft "7A"
check "nothing was sent" test "$(st --arg p "$P" '.panes[$p].rows')" = "$rows"
press "☐"
sleep 2
app_post "/window/snapshot?path=$SHOTS/chat-marks.png" >/dev/null
check "the picture was saved" test -s "$SHOTS/chat-marks.png"
echo "shots: $SHOTS"
finish
