#!/usr/bin/env bash
# § MCP permission card: the card names the service, where its server is and every argument, with
# the server's logo, a favicon or a letter. The fake agent makes each call; the hidden Mac app
# draws each card and saves a picture (WHEEL_SHOTS=<dir>). The `tracker` case fetches github.com's
# favicon over the network.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SHOTS="${WHEEL_SHOTS:-/private/tmp/claude/wheel/shots}"
mkdir -p "$SHOTS"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$CHECKS_DIR/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null
app_post "/focus?space=$S" >/dev/null
app_post "/window/size?w=760&h=900" >/dev/null

# The card the app's state holds, wherever it sits.
CARD='[.. | objects | select(has("buttons") and has("title"))] | first'
waiting() { w perm list | jq -r '.[0].id // empty'; }

# shot <name> <send text> <jq condition on the card>
shot() {
  local name="$1" id
  bg w agent send "$P" "$2" >/dev/null 2>&1
  check "$name: the card is drawn" wait_st "$CARD | $3" 25
  sleep 1
  app_post "/window/snapshot?path=$SHOTS/mcp-mac-$name.png" >/dev/null
  check "$name: pictured at $SHOTS/mcp-mac-$name.png" test -s "$SHOTS/mcp-mac-$name.png"
  st "$CARD | {title, mcp, height}" >"$SHOTS/mcp-mac-$name.json"
  id="$(waiting)"
  w perm answer "$id" deny >/dev/null
  check "$name: the card leaves" wait_st "$CARD == null" 15
  sleep 1
}

shot remote-logo "mcp ask gmail" '.mcp.heading == "Wants to use Gmail" and .mcp.logo and .mcp.read_only'
shot favicon "mcp ask tracker" '.mcp.heading == "Wants to use Tracker" and .mcp.logo'
shot letter "mcp ask memory" '.mcp.heading == "Wants to use Memory" and (.mcp.logo | not) and .mcp.letter == "M"'
shot local "mcp ask local" '.mcp.subtitle == "Runs on this Mac"'
shot long-email "mcp ask email" '.mcp.action == "Send message" and (.mcp.rows | length) == 3 and .mcp.rows[0][1] == "ana@example.com\nlee@example.com"'
shot no-arguments "mcp ask empty" '.mcp.action == "List labels" and (.mcp.rows | length) == 0'
shot not-mcp "permission described" '.mcp == null and .title == "rm -rf build"'
check "no secret of a server's config reaches the log" bash -c "! grep -r SECRET '$LOGS'"
finish
