#!/bin/bash
# Check an agent pane's footer (ADR-0035): the items `chat.footer.items` lists, drawn by the app from the pane's
# footer. A throwaway wheeld running the fake agent over a git project, and the hidden GPUI app (never shown,
# never focused).
# Case 1: the footer draws the project's directory and branch.
# Case 2: a press of the branch copies it, and one of the directory reveals it.
# Case 3: a hand edit of chat.footer.items to "directory" leaves only the directory.
# Case 4: chat.footer.command replaces the items with the command's line.
# Case 5: chat.footer.artifact naming a plugin pane with an items feed draws that feed's items in place of
#         the built-in ones.
# Case 6: a press of one of those items runs the plugin's action.
# Case 7: strip.artifact naming that pane fills the bottom row with its items, and a press there runs the action.
# Case 8: the repo's own statusline plugin draws the repo, the pull request (a stand-in `gh`), the papercuts
#         and the login, and a press of the login opens its folder beside the agent.
# Case 9: a press of an item with a web address goes the way a link in the agent's pane does.
#
#   tools/gpui-footer-plugin.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/footer-plugin}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
FAILS=0
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/proj"
git -C "$T/proj" init -q -b trunk && git -C "$T/proj" -c user.email=a@b.c -c user.name=n commit -q --allow-empty -m init
printf '[agent.claude]\ncommand = "%s"\nhome = "%s"\n' "$FAKE" "$T/claude" > "$T/machine.toml"
mkdir -p "$T/bin"
printf '#!/bin/sh\necho %s\n' "'{\"number\":7,\"url\":\"https://github.com/o/r/pull/7\",\"state\":\"OPEN\"}'" > "$T/bin/gh"
chmod +x "$T/bin/gh"
export PATH="$T/bin:$PATH" XDG_CACHE_HOME="$T/cache"
# The plugin names the login only when there are two or more, and it is pressable only when the agent has a set folder.
mkdir -p "$T/claude"
printf '{"accounts":[{"name":".claude","dirs":["%s"]},{"name":".claude-work","dirs":["%s"]}]}\n' "$T/claude" "$T/claude-work" > "$T/usage.json"
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" --usage-fixture "$T/usage.json" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$PANE" agent --agent claude > "$T/start.txt" 2>&1
echo "space $SPACE: agent pane $PANE"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

zones() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 - "$T/state.json" "$PANE" <<'PY'
import json, sys
try: s = json.load(open(sys.argv[1]))
except Exception: s = {}
print(json.dumps((s.get("panes", {}).get(sys.argv[2]) or {}).get("zones")))
PY
}
# wait_page <python predicate over the zones dict z>: prints the zones when it holds.
wait_page() {
  local z
  for _ in $(seq 1 150); do
    z=$(zones)
    python3 -c 'import json,sys; z=json.loads(sys.argv[1]) or {}; sys.exit(0 if ('"$1"') else 1)' "$z" 2>/dev/null && { echo "$z"; return 0; }
    sleep 0.2
  done
  echo "$z"
  return 1
}
shot() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/$1.png" > /dev/null; }

texts() { python3 -c 'import json,sys; print(json.loads(sys.argv[1])["page"]["texts"])' "$1"; }
Z=$(wait_page '(z.get("page") or {}).get("texts") and any(t=="trunk" for t in z["page"]["texts"])') && pass "1 the footer draws the directory and the branch: $(texts "$Z")" || fail "1 the footer shows $Z"
shot builtin

press() { curl -sf -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/footer/press?pane=$PANE&item=$1" > /dev/null; }
# logged <line prefix>: the app's own log, which its state holds, has such a line.
logged() {
  for _ in $(seq 1 50); do
    curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" 2>/dev/null |
      python3 -c 'import json,sys; sys.exit(0 if any(l.startswith(sys.argv[1]) for l in json.load(sys.stdin)["log"]) else 1)' "$1" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}
press branch && logged "footer: copied trunk" && pass "2 a press of the branch copies it" || fail "2 the branch press"
press directory && logged "footer reveal:" && pass "2 a press of the directory reveals it" || fail "2 the directory press"

printf '[chat.footer]\nitems = "directory"\n' > "$T/proj/wheel.toml"
Z=$(wait_page '(z.get("page") or {}).get("texts") and "trunk" not in z["page"]["texts"] and len(z["page"]["texts"])==1') && pass "3 chat.footer.items = directory leaves one item: $Z" || fail "3 the footer shows $Z"
shot directory-only

printf '[chat.footer]\ncommand = "echo from-command"\nlines = 1\n' > "$T/proj/wheel.toml"
Z=$(wait_page '(z.get("footer") or {}).get("lines") == ["from-command"] and not z.get("page")') && pass "4 chat.footer.command replaces the items" || fail "4 the footer shows $Z"
shot command

mkdir -p "$T/proj/.wheel/plugins/mine"
cat > "$T/proj/.wheel/plugins/mine/wheel-plugin.toml" <<TOML
[plugin]
id = "mine"
version = "1"

[commands.feeds.line]
run = 'echo "{\\"items\\":[{\\"type\\":\\"text\\",\\"id\\":\\"hello\\",\\"text\\":\\"from-my-plugin\\",\\"press\\":{\\"type\\":\\"action\\",\\"action\\":\\"mine.touch\\"}}]}"'
output = "json"

[commands.actions.touch]
run = 'touch $T/pressed'

[[pane]]
id = "line"
title = "Line"
items = "mine.line"
actions = ["mine.touch"]
TOML
printf '[chat.footer]\nartifact = "mine:line"\n' > "$T/proj/wheel.toml"
Z=$(wait_page '(z.get("page") or {}).get("texts") == ["from-my-plugin"]') && pass "5 chat.footer.artifact draws the plugin's items" || fail "5 the footer shows $Z"
shot plugin
press hello
for _ in $(seq 1 100); do [ -f "$T/pressed" ] && break; sleep 0.2; done
[ -f "$T/pressed" ] && pass "6 a press runs the plugin's action" || fail "6 the action did not run"
title() { curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" 2>/dev/null | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("title",{}).get("strip")))'; }
rm -f "$T/pressed"
printf '[strip]\nartifact = "mine:line"\n' > "$T/proj/wheel.toml"
S=""
for _ in $(seq 1 150); do S=$(title); case "$S" in *from-my-plugin*) break ;; esac; sleep 0.2; done
case "$S" in *from-my-plugin*) pass "7 strip.artifact fills the bottom row" ;; *) fail "7 the bottom row shows $S" ;; esac
shot strip-plugin
curl -sf -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/strip/press?item=hello" > /dev/null
for _ in $(seq 1 100); do [ -f "$T/pressed" ] && break; sleep 0.2; done
[ -f "$T/pressed" ] && pass "7 a press in the bottom row runs the action" || fail "7 the bottom row's action did not run"

git -C "$T/proj" remote add origin https://github.com/o/r.git
mkdir -p "$T/proj/.claude"
printf '2026-01-01T00:00:00Z - a\n2026-01-02T00:00:00Z - b\n' > "$T/proj/.claude/papercuts.md"
ln -s "$ROOT/plugins/statusline" "$T/proj/.wheel/plugins/statusline"
printf '[chat.footer]\nartifact = "statusline:footer"\n' > "$T/proj/wheel.toml"
Z=$(wait_page '{"r", "#7 trunk", "2", ".claude"} <= set((z.get("page") or {}).get("texts") or [])') && pass "8 the statusline plugin draws: $(texts "$Z")" || fail "8 the footer shows $Z"
shot statusline
before=$(w pane ls | grep -c .)
press profile
after=$before
for _ in $(seq 1 100); do after=$(w pane ls | grep -c .); [ "$after" -gt "$before" ] && break; sleep 0.2; done
[ "$after" -gt "$before" ] && pass "8 a press of the login opens its folder" || fail "8 no pane opened ($before, $after)"
press repo && logged "page link from $PANE:" && pass "9 a press of the repo opens its link as the pane's links open" || fail "9 the repo press"
echo "shots: $T/builtin.png $T/directory-only.png $T/command.png $T/plugin.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
