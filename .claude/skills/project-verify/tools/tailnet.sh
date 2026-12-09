#!/usr/bin/env bash
# The tailnet route on a throwaway wheeld (ADR-0062): off by default, on until it asks for a login,
# off again, a terminal kept through a re-exec with the node on, and a prompt exit. The node asks
# Tailscale for a login link and is never logged in to any tailnet.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

start_daemon
state() { w status --json | jq -r '.tailnet.state'; }
is() { [ "$(state)" = "$1" ]; }

eq "off by default" "$(state)" off
check "no node state is made while off" test ! -e "$INST/tailnet"
hostcmd() { "$WHEELD" --listen "127.0.0.1:$PORT" --token-file "$INST/token" "$@"; }
up="$(hostcmd tailnet up)"
eq "wheeld tailnet up without a terminal: one JSON line once it waits on a login" "$(jq -r '.state' <<<"$up")" needs_login
check "wheeld tailnet up gives the login link" jq -e '.login_url | startswith("https://login.tailscale.com/")' <<<"$up"
check "on: the node asks for a login" is needs_login
check "status gives this machine the login link" sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' status --json | jq -e '.tailnet.login_url | startswith(\"https://login.tailscale.com/\")'"
check "the login link is in no log" sh -c "! grep -q 'tailscale.com/a/' '$(LOG)' '$SCR/wheeld.out'"
eq "wheeld tailnet down" "$(hostcmd tailnet down)" "the tailnet node is off"
check "off again closes the node" poll 20 is off
has_log "tailnet node stopped"

w config set server.tailnet.enabled true --machine >/dev/null
check "on again" poll 30 is needs_login
mkdir -p "$SCR/a"
space="$(w space new --dir "$SCR/a")"
pane="$(w space ls | jq -r --arg s "$space" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane start "$pane" terminal >/dev/null
answers() { w term send "$pane" "echo $1-\$((40+2))" --enter >/dev/null 2>&1; sleep 1; w term read "$pane" | grep -q "^$1-42"; }
check "a terminal runs with the node on" poll 10 answers before
kill -USR1 "$DPID"
check "the node comes back after a re-exec" poll 30 is needs_login
check "the terminal kept running through it" poll 10 answers after
kill -TERM "$DPID"
gone() { ! kill -0 "$DPID" 2>/dev/null; }
check "wheeld exits on SIGTERM with the node on" poll 10 gone
check "no panic in the log" sh -c "! grep -E 'panic|fatal error' '$(LOG)' '$SCR/wheeld.out'"
finish
