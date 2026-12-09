#!/usr/bin/env bash
# § The session switcher (ADR-0061, wheel-grl9.3.4): the title row's session pill opens a card with
# a "Filter or create…" field, a section per host (a heading with a new-session button that makes
# a session on that host, then its sessions with the shown one checked and each its agents' most
# urgent mark), then New Session ⌘N and Add Remote Host…, laid out as Rex's (194 pt wide, 28 pt
# rows). The spaces are the title row's tabs and never rows here.
# Case 2: the host section lists every session and checks the shown one. Also choosing a session, ⌘1–⌘3
# from the window, the filter, create-from-filter, the keyboard, and the heading's button. Shots
# go to $WHEEL_SHOTS (default $SCR/shots): one-host, filtered, create-from-filter. Several hosts are
# not driven here: a second host needs a paired wheeld, and pairing keeps its credential in the
# login Keychain, which a hidden run must not prompt for; `core/src/switcher.rs`'s tests cover the
# rows for several hosts.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
unset WHEEL_PANE

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
shot() { app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null && echo "     shot $SHOTS/$1.png"; }
sw() { app_get /state | jq -r "$@"; }
menu() { sw "$@"; }

start_daemon --state-file "$SCR/spaces.json"
for n in wheel game-port logship; do mkdir -p "$SCR/$n"; done
S1="$(w space new --dir "$SCR/wheel" --name wheel)"
S2="$(w space new --dir "$SCR/game-port" --name game-port)"
S3="$(w space new --dir "$SCR/logship" --name logship)"
# A terminal in each space's pane: an empty pane's picker takes ⌘1…⌘5 ahead of the space keys.
pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
for s in "$S1" "$S2" "$S3"; do w pane start "$(pane_of "$s")" terminal >/dev/null; done

launch_app "WHEEL_GPUI_SERVERS_FILE=$SCR/servers.json"
check "the app connects" wait_st '.connection == "connected"' 20
app_post "/window/size?w=1440&h=900" >/dev/null
app_post "/focus?space=$S2" >/dev/null
sleep 1
eq "the shown space is game-port" "$(sw '.active')" "$S2"

# Two more sessions, so the picker has sessions to list beside the shown one.
MAIN="$(w session ls --json | jq -r '.[0].id')"
WORK="$(w session new work)"
GROVE="$(w session new lucid-grove)"
sleep 1

# Case 2: open it from the session pill, as a person does.
app_post "/title?id=host" >/dev/null
check "a press on the session pill opens the switcher" wait_st '.title.menu.kind == "switcher"' 5
check "the switcher lists the three sessions" wait_st '[.title.menu.rows[] | select(.id | startswith("session:"))] | length == 3' 5
eq "the filter field says Filter or create…" "$(menu '.title.menu.placeholder')" "Filter or create…"
eq "one host heading" "$(menu '[.title.menu.rows[] | select(.heading)] | length')" "1"
eq "case 2: the host section lists the sessions in order, and no space" "$(menu -c '[.title.menu.rows[] | select(.heading | not) | .id | select(startswith("session:") or startswith("space:"))]')" "[\"session:local:$MAIN\",\"session:local:$WORK\",\"session:local:$GROVE\"]"
eq "case 2: exactly the shown session is checked" "$(menu -c '[.title.menu.rows[] | select(.checked) | .id]')" "[\"session:local:$MAIN\"]"
eq "the shown session starts selected" "$(menu '.title.menu.selected')" "session:local:$MAIN"
eq "the actions close the card, in order" "$(menu -c '[.title.menu.rows[-2:][] | [.id, .title, .keys] | join("|")]')" '["new-session|New Session|⌘N","add-server|Add Remote Host…|"]'
eq "the card is 194 pt wide and the field 182 x 30" "$(menu -c '[.title.menu.card[2], .title.menu.field[2], .title.menu.field[3]]')" "[194.0,182.0,30.0]"
eq "the sessions sit 28 pt apart" "$(menu -c '[.title.menu.rows[] | select(.id | startswith("session:")) | .frame[1]] | [.[1] - .[0], .[2] - .[1]]')" "[28,28]"
eq "the host heading's button sits in the heading" "$(menu '.title.menu.rows[] | select(.heading) | .button.id | startswith("new-session:")')" "true"
shot one-host

# Keyboard, through the switcher route (a hidden window has no focused input to take real keys): Down moves the selection, Return chooses.
app_post "/switcher?action=key&key=down" >/dev/null
eq "Down moves to the next session" "$(menu '.title.menu.selected')" "session:local:$WORK"
app_post "/switcher?action=key&key=down" >/dev/null
app_post "/switcher?action=key&key=up" >/dev/null
eq "Up moves back through the sessions" "$(menu '.title.menu.selected')" "session:local:$WORK"
app_post "/switcher?action=key&key=enter" >/dev/null
check "Return shows the selected session and closes the card" wait_st ".title.menu == null and .session == \"$WORK\"" 5
app_post "/title?id=host" >/dev/null
check "it opens again" wait_st '.title.menu.kind == "switcher"' 5
app_post "/switcher?action=select&item=session:local:$MAIN" >/dev/null
check "choosing a session row switches back to it" wait_st ".title.menu == null and .session == \"$MAIN\"" 5
sleep 1

# Filter: typing narrows the rows, drops the actions.
app_post "/title?id=host" >/dev/null
check "it opens again" wait_st '.title.menu.kind == "switcher"' 5
app_post "/switcher?action=type&text=GROVE" >/dev/null
check "typed keys land in the filter field" wait_st '.title.menu.filter == "GROVE"' 5
check "typing a filter narrows the rows" wait_st '.title.menu.rows | map(.id) | length == 2' 5
eq "the heading stays and only lucid-grove matches" "$(menu -c '[.title.menu.rows[] | select(.heading | not) | .title]')" '["lucid-grove"]'
eq "the filter drops the actions" "$(menu '[.title.menu.rows[] | select(.id == "new-session")] | length')" "0"
eq "the keyboard is on the match" "$(menu '.title.menu.selected')" "session:local:$GROVE"
shot filtered

# Create from the filter: nothing matches, so the field offers a session with that name.
app_post "/switcher?action=type&text=night-shift" >/dev/null
check "nothing matching offers to create" wait_st '.title.menu.rows | length == 1 and .[0].id == "create"' 5
eq "the row names the text" "$(menu '.title.menu.rows[0].title')" "Create session “night-shift”"
shot create-from-filter
NSESS="$(w session ls --json | jq 'length')"
app_post "/switcher?action=key&key=enter" >/dev/null
check "Return makes a session named by the text" poll 10 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' session ls --json | jq '[.[] | select(.name == \"night-shift\")] | length')\" = 1 ]"
eq "one session more" "$(w session ls --json | jq 'length')" "$((NSESS + 1))"
check "the window shows the new session and the card closed" wait_st '.title.menu == null' 5
sleep 1

# ⌘1–⌘3 reach the shown session's spaces, the title row's tabs.
app_post "/switcher?action=close" >/dev/null
app_post "/title?id=host" >/dev/null
check "reopen to go back to the first session" wait_st '.title.menu.kind == "switcher"' 5
app_post "/switcher?action=select&item=session:local:$MAIN" >/dev/null
check "back on the first session" wait_st ".title.menu == null and .session == \"$MAIN\"" 5
sleep 1
app_post "/key?keys=cmd%2B2" >/dev/null
check "⌘2 shows the second space, its tab marked" wait_st ".active == \"$S2\" and ([.title.row[] | select(.active and (.id | startswith(\"tab-\"))) | .id] == [\"tab-$S2\"])" 5
app_post "/key?keys=cmd%2B1" >/dev/null
check "⌘1 shows the first space" wait_st ".active == \"$S1\"" 5

# The heading's button makes a session on its host and shows it.
app_post "/title?id=host" >/dev/null
check "reopen for the heading's button" wait_st '.title.menu.kind == "switcher"' 5
NSESS="$(w session ls --json | jq 'length')"
app_post "/switcher?action=select&item=new-session:local" >/dev/null
check "the heading's button makes a session on its host" poll 10 sh -c "[ \"\$('$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' session ls --json | jq 'length')\" = $((NSESS + 1)) ]"
check "the card closed" wait_st '.title.menu == null' 5
app_post "/title?id=host" >/dev/null
check "reopen for Esc" wait_st '.title.menu.kind == "switcher"' 5
app_post "/switcher?action=key&key=escape" >/dev/null
eq "Esc closes the card" "$(menu '.title.menu')" "null"

app_post "/switcher?action=close" >/dev/null
finish
