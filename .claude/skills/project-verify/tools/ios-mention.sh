#!/usr/bin/env bash
# Phone message box: `@` opens the pane list (this space's, then every server's as words are typed), a tap or Tab
# leaves a chip, one delete takes it out, the agent receives the pane's tag and reference block, and a block in the
# draft turns back into its chip. Driven by WheelPhoneUITests/MentionListUITests against this script's own two
# wheelds, "dev" (the fake agent) and "mac".
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator. Run with
# `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

free_after() { local p=$(($1 + 1)); while ! port_free "$p"; do p=$((p + 1)); done; echo "$p"; }
toml() { printf '[agent.claude]\ncommand = "%s"\n[server]\nname = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$1" "$2"; }
first_pane() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
terminal() { w pane start "$1" terminal >/dev/null; w pane rename "$1" "$2" >/dev/null; }

use_fake_agent
# The second machine, "mac": its own daemon, kept beside the one the libraries clean up.
PORT="$(pick_port)"; INST="$SCR/inst-mac"; mkdir -p "$INST"; toml mac "$(free_after "$PORT")" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces-mac.json"
mkdir -p "$SCR/remote"
terminal "$(first_pane "$(w space new --dir "$SCR/remote")")" "remote logs"
MAC_DPID="$DPID"; BG_PIDS+=("$MAC_DPID"); DPID=""
export SECOND_DAEMON_URL="ws://127.0.0.1:$PORT/ws" SECOND_DAEMON_TOKEN="$INST/token"

INST="$SCR/inst"; PORT="$(free_after $((PORT + 1)))"; toml dev "$(free_after "$PORT")" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/wheel" "$SCR/other"
P1="$(first_pane "$(w space new --dir "$SCR/wheel")")"
P2="$(w pane split "$P1" right)"
w pane start "$P1" agent >/dev/null
terminal "$P2" "build logs"
terminal "$(first_pane "$(w space new --dir "$SCR/other")")" "deploy watch"
AGENT="$(w space ls | jq -r --arg p "$P1" '[.spaces[].root | .. | select(.node? == "pane" and .id == $p)][0].agent')"

ios_ui_start MentionListUITests
ios_ui_finish mention
read_back="$(w agent read "$AGENT")"
expect_out "\[pane dev/$P2\] now" "the agent receives the pane's tag in the sentence" echo "$read_back"
expect_out "term read $P2" "and the pane's reference block" echo "$read_back"
finish
