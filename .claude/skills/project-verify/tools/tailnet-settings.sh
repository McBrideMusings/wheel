#!/usr/bin/env bash
# Settings › Devices' tailnet line in the hidden Mac app (ADR-0062): off, turned on until wheeld
# asks for a login, off again, a revoked device allowed back, and the states only a logged-in node
# reaches, drawn. The node asks Tailscale for a login link and is never logged in to any tailnet.
# SHOTS=<dir> saves a snapshot of each state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

now=$(($(date +%s) * 1000))
cat >"$INST/devices.json" <<EOF
[{"id":"d1","name":"Wheel on studio","hash":"00","node":"n1","paired_ms":$now,"last_seen_ms":$now},
 {"id":"d2","name":"old-laptop","hash":"","node":"n2","refused":true,"paired_ms":$now,"last_seen_ms":$now}]
EOF
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
w space new --dir "$SCR/a" >/dev/null
launch_app

shot() {
  [ -z "${SHOTS:-}" ] && return 0
  sleep 0.3
  app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null
}
line() { st -c '.settings.tailnet | [.state, .text, .button, .enabled, .turn_off]'; }
at() { wait_st --arg s "$1" '.settings.tailnet.state == $s' "${2:-10}"; }

app_post "/settings?action=open" >/dev/null
app_post "/settings?action=tab&tab=devices" >/dev/null
check "Devices opens with both devices" wait_st '.settings.tab == "devices" and (.settings.devices | length) == 2'
check "off by default" at off
eq "off: Turn On, no Turn Off" "$(line)" '["off","Off","Turn On",true,false]'
shot off

app_post "/settings?action=tailnet&on=1" >/dev/null
check "turned on: the node asks for a login, and the line follows unasked" at needs_login 40
eq "login: the button opens the page" "$(line)" '["needs_login","Log this Mac in to your tailnet","Open Login Page",true,true]'
check "the key is in the machine's file" grep -q 'enabled = true' "$INST/wheel.toml"
shot login

app_post "/settings?action=tailnet&on=0" >/dev/null
check "turned off: the line follows" at off 30

app_post "/settings?action=allow&id=d2" >/dev/null
check "Allow takes the revoked device off the list" wait_st '[.settings.devices[].id] == ["d1"]'

app_post "/settings?action=tailnet&show=running&url=https%3A%2F%2Fwheel-mac.tail1234.ts.net" >/dev/null
eq "connected: the address and Copy Address" "$(line)" '["running","https://wheel-mac.tail1234.ts.net","Copy Address",true,true]'
shot running
app_post "/settings?action=tailnet&show=failed&problem=HTTPS%20certificates%20are%20off%20for%20this%20tailnet%3A%20turn%20them%20on%20under%20DNS%20in%20the%20admin%20console%20and%20wheeld%20tries%20again" >/dev/null
eq "failed: the button opens Tailscale" "$(st -c '.settings.tailnet | [.state, .button, .enabled, .turn_off]')" '["failed","Open Tailscale",true,true]'
shot failed

finish
