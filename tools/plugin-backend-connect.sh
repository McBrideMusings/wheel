#!/bin/bash
# Check a package's `[backend] connect` against a throwaway wheeld: the clock fixture's manifest
# names a unix socket beside its command. wheeld connects when something listens there and never
# starts the command; with nothing listening it starts the command. The command writes a marker
# file, so a start is visible. Prints PASS or FAIL per check. Uses no GUI, focus, mouse or
# keyboard. Everything it starts is killed by pid at the end.
#
#   tools/plugin-backend-connect.sh   # uses target/debug/wheeld and target/debug/wheel
#   WHEELD=... WHEEL=... tools/plugin-backend-connect.sh
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${TMPDIR:-/tmp}/wheel-pbc
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
FAILS=0
PIDS=()
SOCK=$T/clock.sock
MARK=$T/started.marker
CLOCK=$T/pkg/.wheel/plugins/clock/backend.py

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

cleanup() {
  for pid in "${PIDS[@]}" ${LISTEN_PID:-}; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}" ${LISTEN_PID:-}; do kill -9 "$pid" 2>/dev/null; done
  pkill -9 -f "$CLOCK" 2>/dev/null
}
trap cleanup EXIT

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/pkg/.wheel/plugins" "$T/bad/.wheel/plugins"
# A wheel.toml marks each folder as a project, so its .wheel/plugins is read.
: > "$T/pkg/wheel.toml"
: > "$T/bad/wheel.toml"
cp -R "$ROOT/tools/fixtures/plugins/clock" "$T/pkg/.wheel/plugins/clock"
printf '[plugin]\nid = "clock"\nversion = "0.1.0"\n\n[backend]\ncommand = "echo started >> %s; exec python3 backend.py"\nconnect = "unix://%s"\ntransport = "stdio"\n\n[[pane]]\nid = "main"\ntitle = "Clock"\nscript = "main.luau"\nreads = ["clock.now", "clock.lines"]\nactions = ["clock.echo"]\n' \
  "$MARK" "$SOCK" > "$T/pkg/.wheel/plugins/clock/wheel-plugin.toml"
cp -R "$ROOT/tools/fixtures/plugins/clock" "$T/bad/.wheel/plugins/clock"
printf '[plugin]\nid = "clock"\nversion = "0.1.0"\n\n[backend]\ncommand = "python3 backend.py"\nconnect = "unix://rel.sock"\n\n[[pane]]\nid = "main"\ntitle = "Clock"\nscript = "main.luau"\nreads = ["clock.now"]\n' \
  > "$T/bad/.wheel/plugins/clock/wheel-plugin.toml"
: > "$T/machine.toml"

"$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
WHEELD_PID=$!
PIDS+=($WHEELD_PID)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
poll() {
  local n=$(( $1 * 10 ))
  shift
  for _ in $(seq 1 "$n"); do
    "$@" > /dev/null 2>&1 && return 0
    sleep 0.1
  done
  return 1
}
make_pane() {
  SPACE=$(w space new --dir "$1")
  PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
  w pane kind "$PANE" plugin --plugin clock --plugin-pane main > /dev/null
}
start_listener() { python3 "$CLOCK" --listen "unix:$SOCK" >> "$T/listener.log" 2>&1 & LISTEN_PID=$!; }
ticks() { w plugin feed "$PANE" clock.now --count 2 2>/dev/null | grep -q '"tick"'; }
ls_has() { w plugin ls --space "$SPACE" 2>&1 | grep -q -- "$1"; }
marks() { [ -f "$MARK" ] && wc -l < "$MARK" | tr -d ' ' || echo 0; }

make_pane "$T/pkg"
echo "space $SPACE pane $PANE"

# 1 something listens: wheeld attaches, and the command is never started.
start_listener
poll 20 nc -zU "$SOCK"
poll 20 ticks \
  && pass "with a listener on connect, the pane reads the clock" \
  || fail "the pane reads the clock: $(w plugin feed "$PANE" clock.now --count 1 2>&1 | head -2)"
[ "$(marks)" = 0 ] && pass "the command was never started (no marker)" || fail "the command was started: marker has $(marks) line(s)"
ls_has "backend: running (attached) unix://$SOCK" \
  && pass "plugin ls says attached, with the socket" \
  || fail "plugin ls says attached: $(w plugin ls --space "$SPACE" 2>&1 | grep -A4 '^clock')"
grep -q "attached to unix://$SOCK" "$T/logs/plugins/clock.log" \
  && pass "the plugin log records the attach" || fail "the log records the attach: $(tail -3 "$T/logs/plugins/clock.log")"

# 2 a restart reconnects and never signals the process behind the socket.
CONNECTS=$(grep -c '^connected' "$T/listener.log")
w plugin restart clock --space "$SPACE" > "$T/restart.out" 2>&1
poll 10 ticks && kill -0 "$LISTEN_PID" 2>/dev/null && [ "$(grep -c '^connected' "$T/listener.log")" -gt "$CONNECTS" ] && [ "$(marks)" = 0 ] \
  && pass "plugin restart reconnects, leaves the listener running, starts nothing" \
  || fail "plugin restart: $(cat "$T/restart.out"); $(tail -3 "$T/listener.log")"

# 3 the listener dies: the lost connection follows the restart policy, and with nothing
# listening the next start runs the command.
kill "$LISTEN_PID"; wait "$LISTEN_PID" 2>/dev/null
rm -f "$SOCK"
poll 40 sh -c "[ \"\$(cat '$MARK' 2>/dev/null | wc -l)\" -ge 1 ]" \
  && pass "after the attached socket closes and nothing listens, the command is started" \
  || fail "the command is started once nothing listens: $(w plugin ls --space "$SPACE" 2>&1 | grep -A4 '^clock')"
poll 20 ticks && ls_has "backend: running pid [0-9]* (stdio) echo started" \
  && pass "the started command feeds the pane and plugin ls shows its process" \
  || fail "the started command feeds the pane: $(w plugin ls --space "$SPACE" 2>&1 | grep -A4 '^clock')"
STARTED=$(w plugin ls --space "$SPACE" 2>&1 | sed -n 's/.*backend: running pid \([0-9]*\).*/\1/p' | head -1)

# 4 a listener appears while the command runs: a restart stops wheeld's own process and attaches.
start_listener
poll 20 nc -zU "$SOCK"
w plugin restart clock --space "$SPACE" > "$T/restart2.out" 2>&1
poll 20 ls_has "backend: running (attached)" \
  && pass "a restart with a listener present attaches instead of starting again" \
  || fail "the restart attaches: $(cat "$T/restart2.out"); $(w plugin ls --space "$SPACE" 2>&1 | grep -A4 '^clock')"
[ "$(marks)" = 1 ] && pass "the command ran once in all" || fail "the command ran $(marks) time(s)"
if [ -n "$STARTED" ] && ! kill -0 "$STARTED" 2>/dev/null; then pass "the process wheeld started is stopped by the restart"; else fail "the process wheeld started (pid ${STARTED:-none}) is stopped"; fi
kill -0 "$LISTEN_PID" 2>/dev/null && pass "the listener it attached to is still running" || fail "the listener is still running"

# 5 a connect that is not an absolute unix socket is refused with why.
make_pane "$T/bad"
w plugin ls --space "$SPACE" 2>&1 | grep -q "absolute path" \
  && pass "a relative connect is refused and plugin ls says why" \
  || fail "a relative connect is refused: $(w plugin ls --space "$SPACE" 2>&1 | head -5)"

# 6 wheeld stopping leaves the attached listener running.
kill "$WHEELD_PID"; wait "$WHEELD_PID" 2>/dev/null
sleep 0.5
kill -0 "$LISTEN_PID" 2>/dev/null && pass "wheeld stopping leaves the attached listener running" || fail "wheeld stopping leaves the listener running"

echo
if [ "$FAILS" -eq 0 ]; then echo "all checks passed"; else echo "$FAILS check(s) failed"; fi
exit "$FAILS"
