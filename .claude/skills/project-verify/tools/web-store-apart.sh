#!/usr/bin/env bash
# § Browser storage per wheeld: the hidden Mac app shows the same site in a browser pane of its own
# wheeld (A) and of a paired one (B). A cookie and a localStorage value each pane's wheeld writes
# through `pane eval` are read back by that wheeld alone. B then restarts reporting A's id, and the app
# still knows it by the id it paired with.
#
#   .claude/skills/project-verify/tools/web-store-apart.sh
#   # after `python3 clients/gpui/tools/build.py` and `cargo build -p wheeld -p wheel-cli`
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
B_PID=""
SITE_PID=""
apart_cleanup() { [ -n "$B_PID" ] && kill "$B_PID" 2>/dev/null; [ -n "$SITE_PID" ] && kill "$SITE_PID" 2>/dev/null; app_cleanup; cleanup; }
trap apart_cleanup EXIT

PORT="$(pick_port)"; BPORT="$(pick_port)"; RPORT="$(pick_port)"; SPORT="$(pick_port)"
while [ "$BPORT" = "$PORT" ]; do BPORT="$(pick_port)"; done
while [ "$RPORT" = "$PORT" ] || [ "$RPORT" = "$BPORT" ]; do RPORT="$(pick_port)"; done
while [ "$SPORT" = "$PORT" ] || [ "$SPORT" = "$BPORT" ] || [ "$SPORT" = "$RPORT" ]; do SPORT="$(pick_port)"; done

mkdir -p "$SCR/site" "$SCR/a" "$SCR/b/support" "$SCR/b/logs"
printf '<!doctype html><title>site</title><p>site\n' >"$SCR/site/index.html"
python3 -m http.server "$SPORT" --bind 127.0.0.1 -d "$SCR/site" >"$SCR/site.log" 2>&1 &
SITE_PID=$!

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >"$SCR/b/machine.toml"
start_b() {
  "$WHEELD" --usage-fixture "$(dirname "${BASH_SOURCE[0]}")/no-usage.json" --listen "127.0.0.1:$BPORT" --support-dir "$SCR/b/support" \
    --machine-file "$SCR/b/machine.toml" --log-dir "$SCR/b/logs" --cli "$WHEEL" >>"$SCR/b/wheeld.out" 2>&1 &
  B_PID=$!
}
start_b
b() { env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$BPORT/ws" --token-file "$SCR/b/support/token" "$@"; }
poll 20 b status || { echo "the second wheeld never answered" >&2; exit 1; }
B_ID="$(b status --json | jq -r .host.id)"

SA="$(w space new --dir "$SCR/a")"
SB="$(b space new --dir "$SCR/a")"
pane_of() { "$1" pane ls | awk -v s="$2" '$1 == s {print $2; exit}'; }
PA="$(pane_of w "$SA")"; PB="$(pane_of b "$SB")"
w pane kind "$PA" browser --page "http://127.0.0.1:$SPORT/" >/dev/null
b pane kind "$PB" browser --page "http://127.0.0.1:$SPORT/" >/dev/null

launch_app
app_post "/rename?kind=server&action=commit&name=https%3A%2F%2F127.0.0.1%3A$RPORT" >/dev/null
code="$(b remote pair --address 127.0.0.1)"
app_post "/rename?kind=server&action=commit&name=$(printf '%s' "$code" | jq -sRr @uri)" >/dev/null
CRED="$APP_HOME/Library/Application Support/wheel-gpui/wheel-gpui-server-credentials.json"
check "the app pairs with the second wheeld" poll 20 test -s "$CRED"
app_post "/servers/window?server=$B_ID" >/dev/null

# read_back <w|b> <pane>: the cookie and the stored value the pane's page holds.
read_back() { "$1" pane eval "$2" 'document.cookie + "|" + localStorage.getItem("who")'; }
holds() { [ "$(read_back "$1" "$2")" = "\"$3\"" ]; }
on_site() { "$1" pane eval "$2" 'location.port' | grep -qx "\"$SPORT\""; }
sign_in() { "$1" pane eval "$2" "document.cookie = 'who=$3'; localStorage.setItem('who', '$3'); 1"; }

check "the local wheeld's pane shows the site" poll 30 on_site w "$PA"
check "the paired wheeld's pane shows the site" poll 30 on_site b "$PB"
sign_in w "$PA" a >/dev/null
check "the local wheeld's pane holds its own cookie and value" holds w "$PA" 'who=a|a'
check "the paired wheeld reads neither" holds b "$PB" '|null'
sign_in b "$PB" b >/dev/null
check "the paired wheeld's pane holds its own" holds b "$PB" 'who=b|b'
check "the local wheeld still reads only its own" holds w "$PA" 'who=a|a'
# A build that keeps its storage under the account's home gets nothing of this run left in it.
w pane eval "$PA" "localStorage.removeItem('who'); 1" >/dev/null
b pane eval "$PB" "localStorage.removeItem('who'); 1" >/dev/null

A_ID="$(w status --json | jq -r .host.id)"
kill "$B_PID" && wait "$B_PID" 2>/dev/null
check "the app sees the paired wheeld go down" wait_st --arg b "$B_ID" '.directory[] | select(.server == $b) | .up == false' 20
printf '%s\n' "$A_ID" >"$SCR/b/support/server-id"
start_b
check "the paired wheeld now reports the local one's id" poll 20 sh -c "env -u WHEEL_PANE -u WHEEL_SPACE '$WHEEL' --url 'ws://127.0.0.1:$BPORT/ws' --token-file '$SCR/b/support/token' status --json | grep -qF '$A_ID'"
check "the app is connected to it again" wait_st --arg b "$B_ID" '.directory[] | select(.server == $b) | .up' 40
sleep 1
check "and still knows it by the id it paired with" wait_st --arg b "$B_ID" '.directory[] | select(.server == $b) | .id == $b'
finish
