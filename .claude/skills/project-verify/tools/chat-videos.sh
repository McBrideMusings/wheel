#!/usr/bin/env bash
# Videos in the Mac chat: a sent message's video path and a reply's draw the first frame under a
# play mark, read from wheeld, and `/state`'s `chat_images` lists it with its size. Screenshot to
# WHEEL_SHOTS=<dir>. Needs ffmpeg and a built Mac app.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
command -v ffmpeg >/dev/null || { echo "the video check needs ffmpeg" >&2; exit 2; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

mkdir -p "$SCR/work"
ffmpeg -loglevel error -f lavfi -i testsrc2=size=640x360:rate=30 -t 3 -pix_fmt yuv420p "$SCR/work/clip.mp4"
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message "\`$SCR/work/clip.mp4\`" >/dev/null
app_post "/focus?space=$S" >/dev/null

loaded() { app_get /state | jq -e '[.chat_images[][] | select(.source | endswith("clip.mp4"))] | length > 0 and all(.loaded and .width == 640)' >/dev/null; }
check "the video's first frame loads at its size" poll 30 loaded
sleep 2
app_post "/window/snapshot?path=$SHOTS/chat-video.png" >/dev/null
check "the picture was saved" test -s "$SHOTS/chat-video.png"
app_get /state | jq -c '.chat_images'
# A press on the frame opens the file's address, as the reply's link to it does.
AG="$(w space ls | jq -r --arg p "$P" '[.spaces[].root | .. | select(.id? == $p)][0].agent')"
press() { app_post "/link?agent=$AG&label=clip.mp4&do=click" >/dev/null; }
check "the video's link is pressed" poll 20 press
sleep 3
app_post "/window/snapshot?path=$SHOTS/chat-video-open.png" >/dev/null
app_get /state | jq -c '{files, embeds: [.. | objects | select(has("status") and has("seconds"))]}' | head -c 1200
echo
echo "shots: $SHOTS"
finish
