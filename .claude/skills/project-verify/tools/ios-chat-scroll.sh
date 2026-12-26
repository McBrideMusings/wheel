#!/usr/bin/env bash
# The iPhone transcript on a long conversation (ChatScrollUITests): flicks recorded to `$WHEEL_SHOTS/scroll.mp4`,
# shots across a space switch and across streamed replies at the end and away from it.
# Needs WHEEL_IOS_DERIVED_DATA (a build-for-testing of WheelPhone) and WHEEL_TRANSCRIPT (a Claude Code
# transcript, `<id>.jsonl`, which the agent pane resumes).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"
trap 'rm -rf "$FH"; ios_cleanup' EXIT

FH="$(mktemp -d "${TMPDIR:-/tmp}/wheel-scroll-XXXX")"
mkdir -p "$SCR/proj" "$SCR/other"
DIR="$(cd "$SCR/proj" && pwd -P)"
export CLAUDE_CONFIG_DIR="$FH/claude"
CP="$CLAUDE_CONFIG_DIR/projects/$(printf '%s' "$DIR" | sed 's/[^A-Za-z0-9]/-/g')"
ID="$(basename "$WHEEL_TRANSCRIPT" .jsonl)"
mkdir -p "$CP"
# The store lists a directory's own conversations, so the lines name this one.
sed "s#\"cwd\":\"[^\"]*\"#\"cwd\":\"$DIR\"#g" "$WHEEL_TRANSCRIPT" >"$CP/$ID.jsonl"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$RPORT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

first_pane() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
S="$(w space new --dir "$DIR")"
PA="$(first_pane "$S")"
w space new --dir "$SCR/other" >/dev/null
w pane start "$PA" agent >/dev/null
status_of() { w space ls | jq -r --arg p "$PA" '.. | objects | select(.id? == $p and .node? == "pane") | .status.kind // ""'; }
ready() { [ "$(status_of)" != working ]; }
check "the agent starts" poll 40 ready
check "the conversation resumes" w agent resume "$PA" "$ID"

# stream: send a reply that arrives in three parts and wait for its end.
stream() { w agent send "$PA" "work gaps" >/dev/null; sleep 3; check "the streamed reply ends" poll 40 ready; sleep 2; }

ios_ui_start ChatScrollUITests/testLongTranscript
step stream-bottom; stream; ack stream-bottom
step record
xcrun simctl io "$UDID" recordVideo --codec h264 --force "$SHOTS/scroll.mp4" >"$SCR/record.log" 2>&1 &
REC=$!
sleep 1
ack record
step recorded
kill -INT "$REC"; wait "$REC"
ack recorded
step stream-away; stream; ack stream-away
ios_ui_finish scroll
finish
