#!/bin/bash
# Check wheel-9jv0.2: `[strip] command` fills the window's bottom row with the last line
# it printed, ANSI colours kept, the project's over this machine's, and `wheel status` lists the
# line and the exit status.
# A throwaway wheeld running the fake agent, and the hidden GPUI app (never shown, never focused).
# Case 1: this machine's command draws in the row, and `status` lists its line and exit 0.
# Case 2: a project's command overrides it; it reads the JSON context and names the space, the
#         pane count and the usage board's agents, in colour.
# Case 3: starting an agent in the space runs it again with the agent in its context.
# Case 4: a failing command draws why, and `status` lists exit 3.
# Case 5: ~/.claude/statusline-command.sh, fed the context's directory, draws its last line.
# Case 6: removing both commands puts the built-in usage strip back.
# Case 7: `wheel strip usage --text` prints the built-in strip as one line.
#
#   tools/gpui-strip-command.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/strip-command}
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
cat > "$T/strip.py" <<'PY'
import json, sys
c = json.load(sys.stdin)
agents = ",".join(a["name"] for a in c["agents"]) or "none"
usage = ",".join(a["id"] for a in c["usage"]["agents"])
print("ignored first line")
print("\x1b[32m%s\x1b[0m panes \x1b[1;38;5;208m%d\x1b[0m agents %s usage %s" % (c["space"]["name"], len(c["panes"]), agents, usage))
PY
machine() {
  printf '[agent.claude]\ncommand = "%s"\n%s' "$FAKE" "$1" > "$T/machine.toml"
}
cat > "$T/machine-strip.toml" <<'TOML'
[strip]
command = 'printf "\033[35mmachine\033[0m %s\n" "$WHEEL_SPACE"'
TOML
machine "$(cat "$T/machine-strip.toml")"
env -u WHEEL_SPACE -u WHEEL_PANE "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
echo "space $SPACE: pane $PANE"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# The row's line as the app drew it, from /state's title.strip_line ("null" while built in).
row() {
  curl -s -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json" 2>/dev/null
  python3 -c 'import json,sys
try: s = json.load(open(sys.argv[1]))
except Exception: s = {}
print(json.dumps((s.get("title") or {}).get("strip_line")))' "$T/state.json"
}
# The space's entry in `wheel status`'s strips, as one JSON line.
listed() {
  w status --json > "$T/status.json" 2>/dev/null
  python3 -c 'import json,sys
s = json.load(open(sys.argv[1]))
print(json.dumps(next((x for x in s.get("strips", []) if x["space"] == sys.argv[2]), None)))' "$T/status.json" "$SPACE"
}
# Waits until the row's line contains $1 (or is null for "null"); prints it.
wait_row() {
  local r
  for _ in $(seq 1 150); do
    r=$(row)
    case "$1" in
      null) [ "$r" = null ] && { echo "$r"; return 0; } ;;
      *) case "$r" in *"$1"*) echo "$r"; return 0 ;; esac ;;
    esac
    sleep 0.2
  done
  echo "$r"
  return 1
}
shot() { curl -s -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/window/snapshot?path=$T/$1.png" > /dev/null; }

R=$(wait_row "machine $SPACE") && pass "1 this machine's command draws in the row: $R" || fail "1 the row shows $R"
L=$(listed)
case "$L" in *'"exit": 0'*) pass "1 status lists it: $L" ;; *) fail "1 status lists $L" ;; esac
shot machine

printf '[strip]\ncommand = "python3 %s/strip.py"\n' "$T" > "$T/proj/wheel.toml"
R=$(wait_row "proj panes 1 agents none usage") && pass "2 the project's command overrides the machine's and reads its context: $R" || fail "2 the row shows $R"
shot project

w pane start "$PANE" agent --agent claude > "$T/start.txt" 2>&1
R=$(wait_row "agents w") && pass "3 starting an agent runs it again: $R" || fail "3 the row shows $R"

printf '[strip]\ncommand = "echo nope >&2; exit 3"\n' > "$T/proj/wheel.toml"
R=$(wait_row "strip.command failed") && pass "4 a failing command draws why: $R" || fail "4 the row shows $R"
L=$(listed)
case "$L" in *'"exit": 3'*) pass "4 status lists exit 3: $L" ;; *) fail "4 status lists $L" ;; esac
shot failed

if [ -x "$HOME/.claude/statusline-command.sh" ]; then
  cat > "$T/statusline.sh" <<'SH'
#!/bin/bash
# The strip's context as Claude Code's status line input: the space's directory as the workspace.
dir=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["space"]["directory"])')
printf '{"workspace":{"current_dir":"%s"},"session_id":"strip-check"}' "$dir" | SHOW_PR=0 SHOW_PR_COUNT=0 "$HOME/.claude/statusline-command.sh"
SH
  chmod +x "$T/statusline.sh"
  printf '[strip]\ncommand = "%s/statusline.sh"\nevery = 30\n' "$T" > "$T/proj/wheel.toml"
  R=$(wait_row "") ; for _ in $(seq 1 150); do R=$(row); case "$R" in null|*failed*|*nope*) sleep 0.2 ;; *) break ;; esac; done
  L=$(listed)
  case "$L" in *'"exit": 0'*) pass "5 the adapted statusline-command.sh draws in the row: $R" ;; *) fail "5 statusline-command.sh: row $R, status $L" ;; esac
  shot statusline
else
  echo "SKIP 5 no ~/.claude/statusline-command.sh"
fi

rm -f "$T/proj/wheel.toml"
machine ""
R=$(wait_row null) && pass "6 removing both commands puts the built-in strip back" || fail "6 the row still shows $R"
L=$(listed)
[ "$L" = null ] && pass "6 status lists no strip for the space" || fail "6 status still lists $L"
shot builtin

TEXT=$(w strip usage --text); CODE=$?
LINES=$(printf '%s\n' "$TEXT" | wc -l | tr -d ' ')
[ "$CODE" = 0 ] && [ "$LINES" = 1 ] && [ -n "$TEXT" ] && pass "7 wheel strip usage --text prints one line: $(printf '%q' "$TEXT")" || fail "7 exit $CODE, $LINES lines: $TEXT"

echo "shots: $T/machine.png $T/project.png $T/failed.png $T/statusline.png $T/builtin.png"
[ "$FAILS" = 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $((FAILS > 0))
