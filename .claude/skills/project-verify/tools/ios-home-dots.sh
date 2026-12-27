#!/usr/bin/env bash
# iPhone home dots with two machines: the orange dot on the chip of the machine with a waiting agent, and the eye's
# orange and green dots (a finished turn nobody saw). Driven by WheelPhoneUITests/HomeUITests/testHomeDots against this
# script's own two wheelds, "dev" and "mac". Shots go to $WHEEL_SHOTS (default $SCR/shots).
#
# Needs WHEEL_IOS_DERIVED_DATA, as ios-home.sh does. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

free_after() { local p=$(($1 + 1)); while ! port_free "$p"; do p=$((p + 1)); done; echo "$p"; }
toml() { printf '[agent.claude]\ncommand = "%s"\n[server]\nname = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$1" "$2"; }
first_pane() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
count_status() { w space ls | jq --arg k "$1" '[.spaces[].root | .. | select(.status?.kind == $k)] | length'; }
# One machine: a space of two agents. Prints their pane ids.
fixture() {
  local s p
  mkdir -p "$SCR/$1"
  s="$(w space new --dir "$SCR/$1")"
  p="$(first_pane "$s")"
  set -- "$p" "$(w pane split "$p" right)"
  for p in "$@"; do w pane start "$p" agent >/dev/null; done
  echo "$*"
}

# The second machine, "mac": its own daemon, kept beside the one the libraries clean up.
PORT="$(pick_port)"; INST="$SCR/inst-mac"; mkdir -p "$INST"; toml mac "$(free_after "$PORT")" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces-mac.json"
fixture api >/dev/null
MAC_DPID="$DPID"; BG_PIDS+=("$MAC_DPID"); DPID=""
export SECOND_DAEMON_URL="ws://127.0.0.1:$PORT/ws" SECOND_DAEMON_TOKEN="$INST/token"

INST="$SCR/inst"; PORT="$(free_after $((PORT + 1)))"; toml dev "$(free_after "$PORT")" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
read -r P1 P2 <<<"$(fixture game)"

ios_ui_start HomeUITests/testHomeDots

if step paired; then
  bg w agent send "$P1" "permission described"
  bg w agent send "$P2" "hello"
  for _ in $(seq 1 60); do [ "$(count_status needs_you)" = 1 ] && [ "$(count_status done)" = 1 ] && break; sleep 0.5; done
  eq "one agent waits on dev" "$(count_status needs_you)" 1
  eq "one finished unseen on dev" "$(count_status done)" 1
  ack paired
fi

ios_ui_finish home
finish
