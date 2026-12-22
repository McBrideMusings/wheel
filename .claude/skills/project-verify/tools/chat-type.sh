#!/usr/bin/env bash
# § Chat text settings: chat.font.family, chat.font.size, chat.line_height,
# chat.paragraph_spacing, chat.bold.* and chat.text.color reach the Mac transcript. Saves a picture per family to WHEEL_SHOTS
# (`chat-type-<family>.png`) to be looked at.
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
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message "## A heading

A paragraph with **one bold phrase** in it, long enough to wrap onto a second line so the line height is there to see in the picture, and then a few words more.

A second paragraph, with \`inline code\`.

- A list item
- Another" >/dev/null
app_post "/focus?space=$S" >/dev/null
chat() { st --arg p "$P" '.panes[$p].chat.'"$1"; }
is() { [ "$(chat "$1")" = "$2" ]; }
shot() { sleep 1; app_post "/window/snapshot?path=$SHOTS/chat-type-$1.png" >/dev/null; }

check "the default face is the system's" poll 20 is font_family .SystemUIFont
check "bold defaults to 700, strong, over muted text" poll 5 is bold_weight 700.0
check "bold is not accent" is accent_bold false
check "body is muted" is strong_text false
shot system
w config set --machine chat.font.size 18 >/dev/null
w config set --machine chat.line_height 1.2 >/dev/null
w config set --machine chat.paragraph_spacing 2 >/dev/null
w config set --machine chat.font.family serif >/dev/null
check "the size arrives" poll 5 is font_size 18.0
check "the line height arrives" poll 5 is line_height 1.2
check "the paragraph spacing arrives" poll 5 is paragraph_spacing 2.0
check "serif is Charter" poll 5 is font_family Charter
shot serif
w config set --machine chat.font.family rounded >/dev/null
check "rounded draws as the system face, which has a bold" poll 5 is font_family .SystemUIFont
w config set --machine chat.font.family mono >/dev/null
check "mono arrives" poll 5 is font_family Menlo
shot mono
w config set --machine chat.font.family system >/dev/null
w config set --machine chat.bold.weight 600 >/dev/null
w config set --machine chat.bold.color accent >/dev/null
w config set --machine chat.text.color strong >/dev/null
check "the bold weight arrives" poll 5 is bold_weight 600.0
check "the accent bold arrives" poll 5 is accent_bold true
check "the strong body arrives" poll 5 is strong_text true
shot accent
echo "shots: $SHOTS"
finish
