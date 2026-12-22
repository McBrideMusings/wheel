#!/usr/bin/env bash
# § Settings as a pane: a pane set to `settings` draws the settings pages beside a chat, the floating
# window still opens, and the Chat page's sample follows a type setting. Saves pictures to WHEEL_SHOTS
# (`pane-*.png`, `window.png`, `picker.png`) to be looked at.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS" "$SCR/work" "$SCR/work2"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message "## A heading

A paragraph with **one bold phrase** in it." >/dev/null
Q="$(w pane split "$P" right)"
app_post "/focus?space=$S" >/dev/null
sleep 1
kind() { w space ls | jq -e --arg p "$Q" --arg k "$1" '[.. | objects | select(.id? == $p) | .kind] == [$k]' >/dev/null; }
shot() { app_post "/window/snapshot?path=$SHOTS/$1.png${2:-}" >/dev/null; }

check "the empty pane's picker lists Settings" wait_st '[.. | objects | select(.kind? == "wheel") | .id] == ["settings"]' 10
shot picker
w pane kind "$Q" settings >/dev/null
check "the pane is a settings pane" poll 5 kind settings
app_post "/settings?action=tab&tab=chat" >/dev/null
check "the chat settings are asked for with no settings window" wait_st '.settings.open == false' 5
sleep 2
shot pane-chat
w config set --machine chat.font.size 18 >/dev/null
w config set --machine chat.font.family serif >/dev/null
sleep 2
shot pane-chat-serif-18
check "changing the type redraws the pane" bash -c "! cmp -s '$SHOTS/pane-chat.png' '$SHOTS/pane-chat-serif-18.png'"
# The keyboard: a field edited in the pane takes typed keys, Return saves it and Escape puts it back.
app_post "/focus?pane=$Q" >/dev/null
app_post "/settings?action=edit&layer=global&key=chat.font.size&text=1" >/dev/null
sleep 1
app_post "/type?text=6" >/dev/null
app_post "/key?keys=enter" >/dev/null
size16() { w config get chat.font.size | grep -qw 16; }
check "keys typed into a pane field are saved by Return" poll 5 size16
app_post "/settings?action=edit&layer=global&key=chat.font.size&text=2" >/dev/null
sleep 1
app_post "/key?keys=escape" >/dev/null
check "Escape leaves a pane field unsaved" wait_st '.settings.editing == null and .settings.open == false' 5
check "the size is still the saved one" size16

# A settings pane in another space writes that space's file.
S2="$(w space new --dir "$SCR/work2")"
P2="$(w space ls | jq -r --arg s "$S2" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane kind "$P2" settings >/dev/null
app_post "/focus?space=$S" >/dev/null
check "the pane's project is its space" wait_st ".settings.project == \"$S\"" 5
app_post "/focus?space=$S2" >/dev/null
check "switching spaces moves the project with it" wait_st ".settings.project == \"$S2\"" 5
app_post "/focus?space=$S" >/dev/null

# A confirmation asked from the pane is drawn over the window's middle, not the pane's corner.
app_post "/settings?action=tab&tab=artifacts" >/dev/null
sleep 2
app_post "/builtins?action=install&name=diff" >/dev/null
sleep 2
app_post "/builtins?action=ask-remove&name=diff" >/dev/null
sleep 2
shot pane-confirm
app_post "/key?keys=escape" >/dev/null

app_post "/settings?action=tab&tab=interface" >/dev/null
sleep 1
shot pane-interface
app_post "/settings?action=open" >/dev/null
check "the floating settings window still opens" wait_st '.settings.open == true' 5
app_post "/settings?action=tab&tab=chat" >/dev/null
sleep 1
shot window "&of=settings"
check "the pictures were drawn" test -s "$SHOTS/window.png" -a -s "$SHOTS/pane-interface.png"
echo "shots: $SHOTS"
finish
