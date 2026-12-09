#!/usr/bin/env bash
# § 2b Spaces and the split tree: ids, splits, a close, restart, unknown kinds kept. wheeld keeps no active space and no focus (ADR-0021).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

STATE="$SCR/spaces.json"
PROJ="$SCR/proj"
mkdir -p "$PROJ"
start_daemon --state-file "$STATE"

ls_field() { w space ls | jget "$1"; }

eq "space new prints s1" "$(w space new --dir "$PROJ")" "s1"
eq "one space" "$(ls_field spaces)" "1"
eq "the space is named for its directory" "$(ls_field spaces.0.name)" "proj"
check "the listing has no active space" test -z "$(ls_field active)"
A="$(ls_field spaces.0.root.id)"
eq "one empty pane" "$(ls_field spaces.0.root.kind)" "empty"
check "a space carries no focus" test -z "$(ls_field spaces.0.focus)"

B="$(w pane split "$A" right)"
check "pane split right prints the new pane id" test -n "$B"
SPLIT="$(ls_field spaces.0.root.id)"
expect_exit 0 "pane kind terminal exits 0" w pane kind "$B" terminal
expect_exit 0 "pane ratio 0.3 exits 0" w pane ratio "$SPLIT" 0.3
expect_exit 0 "pane focus on the first pane exits 0" w pane focus "$A"
expect_exit 2 "pane split diagonal exits 2" w pane split "$A" diagonal
expect_exit 6 "pane close p999 exits 6" w pane close p999

# Restart on the same state file: same ids, ratio; the terminal pane gets a new term, alive, in the space's cwd.
TERM_BEFORE="$(ls_field spaces.0.root.b.term)"
restart_daemon
eq "restart keeps the split id" "$(ls_field spaces.0.root.id)" "$SPLIT"
eq "restart keeps the first pane id" "$(ls_field spaces.0.root.a.id)" "$A"
eq "restart keeps the second pane id" "$(ls_field spaces.0.root.b.id)" "$B"
eq "restart keeps ratio 0.3" "$(ls_field spaces.0.root.ratio | awk '{printf "%.2f", $1}')" "0.30"
TERM_AFTER="$(ls_field spaces.0.root.b.term)"
check "the terminal pane has a term id" test -n "$TERM_AFTER"
check "the term id is new" test "$TERM_AFTER" != "$TERM_BEFORE"
eq "status lists that terminal alive" "$(w status | jget terms.0.alive)" "true"
eq "...in the space's cwd" "$(w status | jget terms.0.cwd)" "$PROJ"
w term send "$TERM_AFTER" 'echo pane-$((6*7))' --enter
expect_exit 0 "the restored terminal answers (pane-42)" w term read "$TERM_AFTER" --until pane-42 --timeout 20
has_log "spaces restored.*respawned=1" "log: spaces restored respawned=1"
has_log "space created" "log: space created"
has_log "pane split" "log: pane split"
has_log "pane kind" "log: pane kind"
has_log "split ratio" "log: split ratio"

# Closing a pane lets its sibling take its place.
w space new --dir "$PROJ" >/dev/null
P1="$(w space ls | jget spaces.1.root.id)"
P2="$(w pane split "$P1" right)"     # P1 | P2
P3="$(w pane split "$P2" down)"      # P1 | (P2 / P3)
w pane close "$P3" >/dev/null
eq "A | (B / C), C closed: B is on the right" "$(w space ls | jget spaces.1.root.b.id)" "$P2"
has_log "pane closed" "log: pane closed"

w space new --dir "$PROJ" >/dev/null
Q1="$(w space ls | jget spaces.2.root.id)"
Q3="$(w pane split "$Q1" right)"     # Q1 | Q3
Q2="$(w pane split "$Q1" down)"      # (Q1 / Q2) | Q3
w pane focus "$Q3" >/dev/null
w pane close "$Q3" >/dev/null
eq "(A / B) | C, C closed: the left side is A over B" "$(w space ls | jget spaces.2.root.b.id)" "$Q2"

# Closing a space's last pane closes the space.
w pane close "$Q1" >/dev/null
w pane kind "$Q2" terminal >/dev/null
expect_exit 0 "closing the space's last pane exits 0" w pane close "$Q2"
has_log "space closing: its last pane is gone" "log: the emptied space closes"
eq "two spaces remain" "$(w space ls | jget spaces)" "2"
restart_daemon
eq "restart keeps the two spaces" "$(w space ls | jget spaces)" "2"
w pane close "$P1" >/dev/null; w pane close "$P2" >/dev/null
w pane close "$A" >/dev/null; w pane close "$B" >/dev/null
eq "closing every pane closes every space" "$(w space ls | jget spaces)" "0"
has_log "pty killed" "log: pty killed when a terminal pane closes"

# A pane kind this build does not know is kept whole.
stop_daemon
rm -f "$STATE"
start_daemon --state-file "$STATE"
w space new --dir "$PROJ" >/dev/null
stop_daemon
sed -i '' 's/"kind": "empty"/"kind": "hologram", "depth": 3/' "$STATE"
start_daemon --state-file "$STATE"
HP="$(w space ls | jget spaces.0.root.id)"
eq "the unknown kind is shown unchanged (kind)" "$(w space ls | jget spaces.0.root.kind)" "hologram"
eq "the unknown kind is shown unchanged (depth)" "$(w space ls | jget spaces.0.root.depth)" "3"
w space new --dir "$PROJ" >/dev/null
check "still in the file after another change" grep -q hologram "$STATE"
has_log "unknown pane kind; kept as is.*kind=hologram" "log: unknown pane kind; kept as is"
expect_exit 0 "pane kind p -> terminal exits 0" w pane kind "$HP" terminal
expect_exit 0 "pane close on it exits 0" w pane close "$HP"

# An extra top-level key survives.
stop_daemon
rm -f "$STATE"
start_daemon --state-file "$STATE"
w space new --dir "$PROJ" >/dev/null
stop_daemon
sed -i '' 's/"next_id"/"future_key": {"a": [1, 2]}, "next_id"/' "$STATE"
start_daemon --state-file "$STATE"
has_log "unknown saved key; kept as is.*key=future_key" "log: unknown saved key; kept as is"
w space new --dir "$PROJ" >/dev/null
check "the file still holds future_key after a change" bash -c "plutil -extract future_key.a.1 raw -o - '$STATE' | grep -qx 2"

# Recent directories: newest first, one row per directory, kept across a restart.
stop_daemon
rm -f "$STATE"
start_daemon --state-file "$STATE"
RECENT_A="$SCR/recent-a"
RECENT_B="$SCR/recent-b"
mkdir -p "$RECENT_A" "$RECENT_B"
eq "no recent directory before any space" "$(w space recent --json | jget 0.dir)" ""
for d in "$RECENT_A" "$RECENT_B" "$RECENT_A"; do
  w space close "$(w space new --dir "$d")" >/dev/null
done
eq "space recent lists the newest directory first" "$(w space recent --json | jget 0.dir)" "$(cd "$RECENT_A" && pwd -P)"
eq "space recent lists a directory once" "$(w space recent --json | jget 1.dir)" "$(cd "$RECENT_B" && pwd -P)"
eq "space recent has no third row" "$(w space recent --json | jget 2.dir)" ""
has_log "space recent recorded dir=" "log: space recent recorded dir="
stop_daemon
start_daemon --state-file "$STATE"
eq "the recent list survives a restart" "$(w space recent --json | jget 1.dir)" "$(cd "$RECENT_B" && pwd -P)"
has_log "space recent restored rows=2" "log: space recent restored rows=2"

# The grid balances itself as panes open and close; a divider someone placed stays until `space equalize`.
BS="$(w space new --dir "$PROJ")"
tree() { w space ls | python3 -I -c 'import json,sys
def t(n): return n["id"] if n["node"]=="pane" else "%s%.3f(%s,%s)"%("H" if n["axis"]=="horizontal" else "V",n["ratio"],t(n["a"]),t(n["b"]))
print(t([s for s in json.load(sys.stdin)["spaces"] if s["id"]==sys.argv[1]][0]["root"]))' "$BS"; }
P1="$(tree)"
P2="$(w pane split "$P1" right)"
P3="$(w pane split "$P2" right)"
eq "a third column makes thirds" "$(tree)" "H0.333($P1,H0.500($P2,$P3))"
OUTER="$(w space ls | python3 -I -c 'import json,sys; print([s for s in json.load(sys.stdin)["spaces"] if s["id"]==sys.argv[1]][0]["root"]["id"])' "$BS")"
expect_exit 0 "place the first divider at 0.6" w pane ratio "$OUTER" 0.6
P4="$(w pane split "$P3" right)"
eq "the placed divider stays, the rest share" "$(tree)" "H0.600($P1,H0.333($P2,H0.500($P3,$P4)))"
expect_exit 0 "close a column" w pane close "$P4"
eq "...and again after a close" "$(tree)" "H0.600($P1,H0.500($P2,$P3))"
expect_exit 0 "space equalize exits 0" w space equalize "$BS"
eq "equalize lets the placed divider go" "$(tree)" "H0.333($P1,H0.500($P2,$P3))"
has_log "panes equalized" "log: panes equalized"

finish
