#!/usr/bin/env bash
# § 4 Keys (wheel-e19f): the Ghostty-style keymap, the confirmation sheet and the `keybind`
# setting. Every key goes in through the debug server's `/key` as a key event through the app's own
# key path, so what a keyboard sends reaches the focused pane first; the reply says whether the app
# took it. The keymap printed for each action (`.keymap`), pane focus (`.focus_key`), the layout
# (`wheel space ls`) and `.grid_motion.zoomed` show what each key did.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

# This shell may itself be a Wheel pane: `wheel config set --machine` would read $WHEEL_PANE as a pane of the throwaway daemon.
unset WHEEL_PANE
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/alpha" "$SCR/beta"
A="$(w space new --dir "$SCR/alpha")" B="$(w space new --dir "$SCR/beta")"
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.[0].spaces | length == 2)' 20

# press <keys>: one key as wheeld spells it (shift+cmd+d); the reply is kept for `taken`.
press() { app_post "/key?keys=$(printf %s "$1" | sed 's/+/%2B/g')" >"$SCR/press.json"; }
taken() { jq -r .taken "$SCR/press.json"; }
focus_of() { st .focus_key; }
focus() { app_post "/focus?pane=$1" >/dev/null; wait_st ".focus_key == \"$1\"" 5; }
panes_of() { st --arg s "$1" '.spaces[] | select(.id==$s) | .panes | join(",")'; }
npanes() { st --arg s "$1" '.spaces[] | select(.id==$s) | .panes | length'; }
kind_of() { st --arg p "$1" '.panes[$p].kind'; }
root() { w space ls | jq -c --arg s "$A" '.spaces[] | select(.id==$s) | .root'; }
# newest <space> <known panes, comma separated>: the pane the space has that the list lacks.
newest() { st --arg s "$1" --arg known "$2" '.spaces[] | select(.id==$s) | .panes[] | select(. as $p | ($known | split(",") | index($p)) == null)' | head -1; }

# The keymap carries the Ghostty keys, each once.
for item in "new-space ⌘T" "close-pane ⌘W" "close-space ⌥⌘W" "close-window ⇧⌘W" \
  "split-right ⌘D" "split-down ⇧⌘D" "focus-previous ⌘[" "focus-left ⌥⌘←" \
  "resize-right ⌃⌘→" "equalize-splits ⌃⌘=" "zoom-pane ⇧⌘↩" "next-space ⇧⌘]"; do
  eq "keymap: ${item% *} is ${item#* }" "$(st --arg a "${item% *}" '.keymap[$a]')" "${item#* }"
done
eq "no two actions share a key" "$(st -r '[.keymap[] | select(. != null and . != "")] | group_by(.) | map(select(length > 1) | .[0]) | join(" ")')" ""

app_post "/focus?space=$A" >/dev/null
wait_st ".active == \"$A\"" 5
P1="$(st --arg s "$A" '.spaces[] | select(.id==$s) | .panes[0]')"
focus "$P1"

# ⌘D from an empty pane: a new pane to the right, which holds the focus.
press cmd+d
wait_st ".spaces[] | select(.id==\"$A\") | .panes | length == 2" 10
P2="$(newest "$A" "$P1")"
eq "⌘D splits the focused pane" "$(npanes "$A")" "2"
eq "⌘D focuses the new pane" "$(focus_of)" "$P2"
focus "$P2"
app_post "/kind?pane=$P2&kind=terminal" >/dev/null
wait_st ".panes[\"$P2\"].kind == \"terminal\"" 10
eq "a terminal replaces the empty pane" "$(kind_of "$P2")" "terminal"
T2="$(st --arg p "$P2" '.panes[$p].term')"
check "the pane has a terminal" test "$T2" != null -a -n "$T2"
eq "the terminal holds the keyboard" "$(st --arg p "$P2" '.panes[$p].focused')" "true"

# ⇧⌘D with the terminal holding the keyboard: the app takes it, not the shell.
press shift+cmd+d
eq "⇧⌘D is taken by the app, not given to the terminal" "$(taken)" "true"
wait_st ".spaces[] | select(.id==\"$A\") | .panes | length == 3" 10
P3="$(newest "$A" "$P1,$P2")"
eq "⇧⌘D from a terminal splits it downward" "$(root | jq -r '.b.axis')" "vertical"
eq "⇧⌘D focuses the new pane" "$(focus_of)" "$P3"
focus "$P3"
app_post "/start?pane=$P3&kind=agent&agent=claude" >/dev/null
wait_st ".panes[\"$P3\"].kind == \"agent\"" 15
eq "an agent starts in the new pane" "$(kind_of "$P3")" "agent"

# Moving between panes: ⌘[ ⌘] in tree order, ⌥⌘arrows as drawn.
press cmd+bracket_left
wait_st ".focus_key == \"$P2\"" 5
eq "⌘[ focuses the pane before" "$(focus_of)" "$P2"
press cmd+bracket_right
wait_st ".focus_key == \"$P3\"" 5
eq "⌘] focuses the pane after" "$(focus_of)" "$P3"
press opt+cmd+arrow_left
wait_st ".focus_key == \"$P1\"" 5
eq "⌥⌘← focuses the pane to the left" "$(focus_of)" "$P1"
press opt+cmd+arrow_up
eq "⌥⌘↑ with nothing above leaves the focus" "$(focus_of)" "$P1"

# Dividers and zoom.
press ctrl+cmd+arrow_right
poll 10 sh -c "[ \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' space ls | jq -r --arg s '$A' '.spaces[] | select(.id==\$s) | .root.ratio > 0.54')\" = true ]"
eq "⌃⌘→ moves the divider right by 5%" "$(root | jq -r '.ratio * 100 | round')" "55"
press ctrl+cmd+equal
poll 10 sh -c "[ \"\$($WHEEL --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' space ls | jq -r --arg s '$A' '.spaces[] | select(.id==\$s) | .root.ratio == 0.5')\" = true ]"
eq "⌃⌘= equalizes" "$(root | jq -r '.ratio')" "0.5"
press shift+cmd+enter
wait_st '.grid_motion.zoomed != null' 5
eq "⇧⌘↩ zooms the focused pane" "$(st .grid_motion.zoomed)" "$P1"
press shift+cmd+enter
wait_st '.grid_motion.zoomed == null' 5
eq "and again unzooms it" "$(st .grid_motion.zoomed)" "null"

# Spaces. In an empty pane ⌘1…⌘5 press its picker's shortcuts, so the space keys go from a pane that is not empty.
focus "$P2"
press cmd+2
wait_st ".active == \"$B\"" 5
eq "⌘2 shows the second space" "$(st .active)" "$B"
press shift+cmd+bracket_left
wait_st ".active == \"$A\"" 5
eq "⇧⌘[ shows the space before" "$(st .active)" "$A"
focus "$P2"
press cmd+9
wait_st ".active == \"$B\"" 5
eq "⌘9 shows the last space" "$(st .active)" "$B"
PB="$(st --arg s "$B" '.spaces[] | select(.id==$s) | .panes[0]')"
focus "$PB"
press cmd+1
wait_st ".panes[\"$PB\"].kind == \"terminal\"" 10
eq "⌘1 in an empty pane picks its first shortcut, a terminal" "$(kind_of "$PB")" "terminal"
eq "and stays in its space" "$(st .active)" "$B"
press cmd+1
wait_st ".active == \"$A\"" 5
eq "⌘1 from a terminal shows the first space" "$(st .active)" "$A"

# ⌘W on a terminal running a program asks; Esc keeps it, Return closes it.
focus "$P2"
app_post "/term/type?pane=$P2&text=sleep%20600%0D" >/dev/null
sleep 1
press cmd+w
wait_st '.confirmation != null' 5
eq "⌘W on a running terminal asks first" "$(st .confirmation.title)" "Did you mean to close this pane?"
sleep 0.5
press escape
wait_st '.confirmation == null' 5
eq "Esc in the sheet keeps the pane" "$(kind_of "$P2")" "terminal"
press cmd+w
wait_st '.confirmation != null' 5
sleep 0.5
press enter
wait_st ".spaces[] | select(.id==\"$A\") | .panes | length == 2" 10
eq "Return in the sheet closes it" "$(panes_of "$A")" "$P1,$P3"

# Setting a pane's kind from the palette's actions: an empty pane changes at once.
focus "$P1"
app_post "/action?id=pane-browser" >/dev/null
wait_st ".panes[\"$P1\"].kind == \"browser\"" 10
eq "Show a Browser on an empty pane needs no yes" "$(kind_of "$P1")" "browser"
focus "$P3"
app_post "/action?id=pane-terminal" >/dev/null
wait_st '.confirmation != null' 5
eq "Show a Terminal on an agent pane asks first" "$(st .confirmation.title)" "End this pane's agent?"
app_post "/confirm?answer=yes" >/dev/null
wait_st ".panes[\"$P3\"].kind == \"terminal\"" 10
eq "and yes replaces it" "$(kind_of "$P3")" "terminal"

# ⌘T makes a space and shows it; ⌥⌘W closes it, without asking while its pane is empty.
press cmd+t
wait_st ".spaces | length == 3" 10
C="$(st --arg a "$A" --arg b "$B" '.spaces[] | select(.id != $a and .id != $b) | .id')"
wait_st ".active == \"$C\"" 5
eq "⌘T makes a space and shows it" "$(st .active)" "$C"
press opt+cmd+w
wait_st ".spaces | length == 2" 10
eq "⌥⌘W closes the space" "$(st '.spaces | length')" "2"

# The keybind setting: wheeld stores one spelling, the keymap follows.
expect_exit_out 6 "not a modifier" "a malformed binding is refused" w config set keybind "hyper+k=split-right" --machine
expect_exit 0 "keybind takes Ghostty's spelling" w config set keybind "Super+K=split_right, cmd+d=unbind" --machine
eq "wheeld stores it in its own spelling" "$(w config get keybind)" "cmd+k=split-right,cmd+d=unbind"
wait_st '.keymap["split-right"] == "⌘K"' 10
eq "the keymap follows" "$(st '.keymap["split-right"]')" "⌘K"
BEFORE="$(panes_of "$A")"
# With ⌘D unbound, a terminal holding the keyboard is not given ⌘D by libghostty's own default
# bindings (its split key): the app does not take it. ⌘C and ⌘V stay bound on the surface for copy and paste.
focus "$P3"
eq "a focused terminal holds the keyboard" "$(st --arg p "$P3" '.panes[$p].focused')" "true"
press cmd+d
eq "unbound ⌘D in a terminal is not taken" "$(taken)" "false"
eq "and splits nothing" "$(panes_of "$A")" "$BEFORE"
press cmd+c
eq "⌘C in a terminal is still taken (the surface's copy)" "$(taken)" "true"
press cmd+v
eq "⌘V in a terminal is still taken (the surface's paste)" "$(taken)" "true"
press cmd+k
wait_st ".spaces[] | select(.id==\"$A\") | .panes | length == 3" 10
eq "⌘K splits and the unbound ⌘D did nothing" "$(npanes "$A")" "3"
expect_exit 0 "an action the app lacks is accepted by wheeld" w config set keybind "cmd+j=split-sideways" --machine
expect_exit 0 "unset puts the built-in keys back" w config unset keybind --machine
wait_st '.keymap["split-right"] == "⌘D"' 10
eq "⌘D is Split Right again" "$(st '.keymap["split-right"]')" "⌘D"
check "the app's action log has the split" sh -c "echo '$(st -c .actions_log)' | grep -q split-right"

# ⇧⌘W closes the window; its spaces run on in the background. The app's first window is switched,
# through the host pill's switcher, to an empty session and the second one, which shows the spaces,
# is the one closed. The debug server keeps answering after the window a request went to closes.
W1="$(win_ids | head -1)"
NS="$(w session new Other)"
W2="$(w window new)"
wait_st ".window_info.windows.windows | map(.id) | index(\"$W2\") != null" 10
app_post "/title?id=host&window=$W1" >/dev/null
app_post "/titlemenu?action=select&item=session:local:$NS&window=$W1" >/dev/null
wait_st ".window_info.windows.windows[] | select(.id == \"$W1\") | .session == \"$NS\"" 10
eq "⇧⌘W is taken" "$(app_post "/key?keys=shift%2Bcmd%2Bw&window=$W2" | jq -r .taken)" "true"
wins() { w window ls --json | jq -r "$1"; }
check "the window closes" poll 10 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' window ls --json | jq '.windows | length')\" = 1 ]"
eq "⇧⌘W closes the window and its spaces go to the background" "$(wins '.background | length')" "2"
eq "the debug server still answers for the window left" "$(st '.window')" "$W1"
# The launch window closing moves requests that name no window to the main window key last.
W3="$(w window new)"
wait_st ".window_info.windows.windows | map(.id) | index(\"$W3\") != null" 10
app_post "/key?keys=shift%2Bcmd%2Bw&window=$W1" >/dev/null
check "the launch window closes" poll 10 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' window ls --json | jq '.windows | length')\" = 1 ]"
eq "a request naming no window goes to the window left" "$(st '.window')" "$W3"
finish
