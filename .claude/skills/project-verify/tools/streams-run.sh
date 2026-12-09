#!/usr/bin/env bash
# A `run` stream source (ADR-0030, wheel-tqxw.3): it opens a terminal pane in the group's space,
# the stream reads that pane's output without escapes, typing reaches the program, a stop closes
# the pane, and a pane closed by hand says so while the group keeps running.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

PROJ="$SCR/proj"
mkdir -p "$PROJ"
cat >"$PROJ/wheel.toml" <<'EOF'
[streams.t]
srv = { run = "for i in 1 2 3; do printf '\\033[32mok %s\\033[0m\\n' $i; sleep 0.5; done; read x; echo \"got $x\"; sleep 30" }
tick = "while :; do echo tick; sleep 0.5; done"

[streams.h]
hup = { run = "sh -c \"trap '' HUP; echo holding; sleep 300\"" }
EOF
STATE="$SCR/spaces.json"
start_daemon --state-file "$STATE"
S="$(w space new --dir "$PROJ")"

panes() { w pane ls 2>/dev/null; }
tail_t() { w stream tail t --space "$S" 2>/dev/null; }

check "stream start t succeeds" w stream start t --space "$S"
SRV="$(w status --json | jget streams.0.panes.srv)"
check "status names the srv pane" test -n "$SRV"
expect_out "$SRV" "pane ls lists that pane" panes
expect_out "$SRV +terminal" "that pane is a terminal" panes

has3() { tail_t | grep -q '\[srv\] ok 3'; }
check "the stream shows ok 3 within 8 s" poll 8 has3
OUT="$(tail_t)"
for n in 1 2 3; do expect_out "\[srv\] ok $n\$" "the stream shows [srv] ok $n" printf '%s\n' "$OUT"; done
check "the stream has no escape bytes" sh -c "! printf '%s' \"\$1\" | grep -q \$(printf '\\033')" _ "$OUT"

saved() { grep -q "$SRV" "$STATE"; }
check "the layout with the srv pane is saved" poll 5 saved
check "the saved layout does not keep the run command, so a restore never types it" file_lacks 'got' "$STATE"

check "term send reaches the pane" w term send "$SRV" hello --enter
got() { tail_t | grep -q '\[srv\] got hello'; }
check "what the program prints after the typed text joins the stream" poll 8 got

check "stream stop t succeeds" w stream stop t --space "$S"
gone() { ! panes | grep -q "$SRV"; }
check "stop closes the srv pane" poll 5 gone

check "stream start t again succeeds" w stream start t --space "$S"
SRV2="$(w status --json | jget streams.0.panes.srv)"
check "the new start opened a pane" test -n "$SRV2"
check "pane close on that pane succeeds" w pane close "$SRV2"
closed() { tail_t | grep -q '\[srv\] pane closed'; }
check "closing the pane by hand says [srv] pane closed" poll 6 closed
eq "the group keeps running" "$(w status --json | jget streams.0.running)" "true"
ticks() { [ "$(tail_t | grep -c '\[tick\] tick')" -gt "$1" ]; }
N="$(tail_t | grep -c '\[tick\] tick')"
check "the other source keeps running" poll 5 ticks "$N"
stream_json() { w status --json | plutil -extract streams.0 json -o - -; }
lacks "status no longer names the closed pane" panes stream_json
check "stream stop t after a hand close succeeds" w stream stop t --space "$S"
check "stream start h succeeds" w stream start h --space "$S"
HUP="$(w status --json | plutil -extract streams json -o - - | grep -o '"hup":"[^"]*"' | cut -d'"' -f4)"
holding() { w stream tail h --space "$S" 2>/dev/null | grep -q '\[hup\] holding'; }
check "the hup source prints holding" poll 8 holding
check "pane close on the hup pane succeeds" w pane close "$HUP"
hup_closed() { w stream tail h --space "$S" 2>/dev/null | grep -q '\[hup\] pane closed'; }
check "a pane whose program ignores the hangup still says pane closed" poll 6 hup_closed
check "stream stop h succeeds" w stream stop h --space "$S"

has_log "stream run source started" "wheeld logs the run source's start"
has_log "stream run pane closed" "wheeld logs the pane close on stop"

finish
