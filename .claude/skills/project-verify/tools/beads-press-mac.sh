#!/usr/bin/env bash
# § Beads button press in the Mac app (wheel-3ms1): the hidden GPUI app opens a bead's card in the
# wheelhouse Beads pane and presses its button through the debug server, as a click does. With no
# record the button reads Implement and its command starts an agent pane; the record of that pane
# and its conversation lands in ~/.wheel/bead-panes.json; a second press reads Focus and starts
# nothing; once the pane closes the button reads Resume and its command gets the recorded
# conversation. Runs against this script's own wheeld (a fake agent, a stub `bd` listing one bead,
# HOME in the scratch directory) and the bundle in $WHEEL_MAC_APP. Builds wheelhouse itself.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
(cd "$REPO" && cargo build -q -p wheelhouse) || { echo "cargo build -p wheelhouse failed in $REPO" >&2; exit 2; }

PROJ="$SCR/proj"
HOMEDIR="$SCR/home"
RECORDS="$HOMEDIR/.wheel/bead-panes.json"
mkdir -p "$PROJ/.beads" "$HOMEDIR" "$SCR/bin" "$INST/plugins"
ln -s "$REPO/plugins/wheelhouse" "$INST/plugins/wheelhouse"
git -C "$PROJ" init -q

# `bd list --all` and `bd ready` both list one open task: the press path reads nothing else from bd.
cat >"$SCR/bin/bd" <<'EOF'
#!/bin/sh
echo '[{"id":"tst-1","title":"Try a press","issue_type":"task","status":"open","priority":2}]'
EOF
chmod +x "$SCR/bin/bd"

# Each command starts a fake agent in a new pane and prints its id; Resume also writes what
# $CONVERSATION held, so the check sees the recorded conversation reach it.
cat >"$PROJ/wheel.toml" <<EOF
[beads.task]
start.label = "Implement"
start.run = '''
set -eu
p=\$(wheel pane split "\$WHEEL_PANE" right)
wheel pane start "\$p" agent --message "implement \$BEAD_ID" >&2
echo "\$p"
'''
resume.label = "Resume"
resume.run = '''
set -eu
printf %s "\$CONVERSATION" >"$SCR/resumed"
p=\$(wheel pane split "\$WHEEL_PANE" right)
wheel pane start "\$p" agent --message "resume \$CONVERSATION" >&2
echo "\$p"
'''
focus.label = "Focus"
EOF

use_fake_agent
# The button commands wheelhouse runs reach this script's wheeld, not the one on the default port.
PORT="$(pick_port)"
export WHEEL_URL="ws://127.0.0.1:$PORT/ws" WHEEL_TOKEN_FILE="$INST/token"
SAVED_HOME="$HOME" SAVED_PATH="$PATH"
export HOME="$HOMEDIR" PATH="$SCR/bin:$(dirname "$WHEEL"):$PATH"
start_daemon --state-file "$SCR/spaces.json"
export HOME="$SAVED_HOME" PATH="$SAVED_PATH"
source "$CHECKS_DIR/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SP="$(w space new "$PROJ")"
PANE="$(w pane ls | awk -v s="$SP" '$1 == s {print $2; exit}')"
w pane kind "$PANE" plugin --plugin wheelhouse --plugin-pane beads >/dev/null
launch_app
check "the app shows the project's space" wait_st --arg s "$SP" '[.. | strings | select(. == $s)] | length > 0' 20

plug() { curl -sf -G -X POST -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT/plugin" --data-urlencode "pane=$PANE" "$@"; }
comps() { plug --data-urlencode action=state | jq -r "$@"; }
row() { comps '[.components[] | select(.type=="TableRow" and (.cells | contains("tst-1")))][0] // empty'; }
# The card's button is one of the Modal's actions; a Button's title is its child Text, `<button>@child`.
title() { comps '[.components[] | select(.type == "Text" and (.id | test("^.*/Modal[0-9]+@actions\\.[0-9]+@child$")))][0] // empty'; }
label() { title | jq -r '.text // empty'; }
press_button() { plug --data-urlencode action=press --data-urlencode "component=$(title | jq -r '.id | sub("@child$"; "")')" | jq -r .ok; }
panes() { w pane ls | awk -v s="$SP" '$1 == s {print $2}' | sort | tr '\n' ' '; }
rec() { jq -r --arg k "$PROJ"$'\n'"tst-1" ".[\$k].$1 // empty" "$RECORDS" 2>/dev/null; }
listed() { [ -n "$(row)" ]; }
reads() { [ "$(label)" = "$1" ]; }
recorded_other_than() { local p; p="$(rec pane)"; [ -n "$p" ] && [ "$p" != "$1" ]; }
said() { comps '.state | fromjson? // . | .ran.text // empty' | grep -qF "$1"; }
resumed_with() { [ "$(cat "$SCR/resumed" 2>/dev/null)" = "$1" ]; }

check "the Beads pane lists tst-1" poll 30 listed
# A click on a row raises the Table's rowAction with the row's id, as the client's row click does.
ROW="$(row)"
plug --data-urlencode action=raise --data-urlencode "component=$(printf %s "$ROW" | jq -r .table)" --data-urlencode key=rowAction \
  --data-urlencode 'context={"id":"tst-1"}' >/dev/null
check "pressing the row opens the bead's card with its button" poll 10 reads Implement
eq "the bead's card offers Implement" "$(label)" Implement

BEFORE="$(panes)"
eq "pressing Implement is taken" "$(press_button)" true
check "Implement records a pane in bead-panes.json" poll 60 recorded_other_than none
FIRST="$(rec pane)"
case " $(panes) " in *" $FIRST "*) ok "the recorded pane $FIRST is open in the space" ;; *) fail "the recorded pane is open in the space" "panes: $(panes), record: $FIRST" ;; esac
case " $BEFORE " in *" $FIRST "*) fail "the recorded pane is a new one" "it was there before: $BEFORE" ;; *) ok "the recorded pane is a new one" ;; esac
CONV="$(rec conversation)"
check "the record holds the agent's conversation" test -n "$CONV"
eq "the conversation is the one wheel pane info names" "$(w pane info "$FIRST" | sed -n 's/^Conversation:[[:space:]]*//p')" "$CONV"

# The record and the open pane turn the button into Focus; a press then focuses and starts nothing.
check "the button now reads Focus" poll 20 reads Focus
AFTER_START="$(panes)"
eq "pressing Focus is taken" "$(press_button)" true
check "Focus says it focused the recorded pane" poll 20 said "Focused $FIRST for tst-1"
eq "Focus started no pane" "$(panes)" "$AFTER_START"
eq "Focus left the record alone" "$(rec pane)" "$FIRST"

# Closing the recorded pane turns the button into Resume, whose command gets the recorded conversation.
w pane close "$FIRST" >/dev/null
check "with its pane closed the button reads Resume" poll 20 reads Resume
eq "pressing Resume is taken" "$(press_button)" true
check "Resume's command got the recorded conversation" poll 30 resumed_with "$CONV"
check "Resume records its new pane" poll 60 recorded_other_than "$FIRST"
SECOND="$(rec pane)"
case " $(panes) " in *" $SECOND "*) ok "the resumed pane $SECOND is open in the space" ;; *) fail "the resumed pane is open in the space" "panes: $(panes), record: $SECOND" ;; esac
check "after Resume the button reads Focus again" poll 20 reads Focus
finish
