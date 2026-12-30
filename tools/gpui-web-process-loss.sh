#!/bin/bash
# Check wheel-awdd: a web pane whose WebKit content process or GPU process dies draws again by
# itself, and says so in one log line.
# A throwaway wheeld and the hidden GPUI app (never shown, never focused) with one artifact pane.
# The pane's WebKit processes are the pids the app reports in GET /state (`web_pid`, `gpu_pid`).
# Case 1: SIGKILL the page's web content process: the page loads again and `wheel pane shot` draws it.
# Case 2: SIGKILL the GPU process: `wheel pane shot` draws the page again.
# Case 3: SIGSTOP the GPU process (unresponsive, as WebKit saw it): WebKit gives up on it and
#         cannot end it, the app ends it, and `wheel pane shot` draws the page again.
# Case 4: a content process that ends again within 10 s of that reload leaves the page blank, with
#         one line saying so, and no second reload.
# Each case also checks the app log has one reload line for the pane.
#
#   tools/gpui-web-process-loss.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/web-process-loss}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
STOPPED=""
FAILS=0
cleanup() {
  [ -n "$STOPPED" ] && kill -CONT "$STOPPED" 2>/dev/null
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/proj" "$T/shots"
: > "$T/machine.toml"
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
SITE=$(w artifact new site --space "$SPACE")
cat > "$SITE/index.html" <<'HTML'
<!doctype html><meta name="wheel-scripts" content="any"><title>gpu</title>
<style>body { margin: 0; background: #2a7; } canvas { display: block; }</style>
<canvas id=c width=400 height=300></canvas>
<script>
window.loads = (window.loads || 0) + 1;
const g = document.getElementById("c").getContext("2d");
let n = 0;
(function tick() { g.fillStyle = n++ % 2 ? "#c33" : "#33c"; g.fillRect(0, 0, 400, 300); requestAnimationFrame(tick); })();
</script>
HTML
w pane kind "$PANE" web --artifact site > /dev/null

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
APP=$!
PIDS+=($APP)

evaljs() {
  python3 -c 'import json,sys; print(json.dumps({"pane": sys.argv[1], "js": sys.argv[2]}))' "$1" "$2" > "$T/eval.json"
  curl -s -m 10 -H "$AUTH" -X POST --data-binary @"$T/eval.json" "http://127.0.0.1:$DEBUG/web/eval" 2>/dev/null
}
wait_eval() {
  for _ in $(seq 1 100); do
    out=$(evaljs "$1" "$2")
    case "$out" in *"$3"*) echo "$out"; return 0 ;; esac
    sleep 0.2
  done
  echo "$out"
  return 1
}
# pid_of <web|gpu>: the web pane's content or GPU process, as the app's GET /state reports it
# (the check app shows one web view).
pid_of() {
  curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG/state" > "$T/state.json"
  python3 - "$T/state.json" "$PANE" "$1_pid" <<'PY'
import json, sys
state, pane, key = json.load(open(sys.argv[1])), sys.argv[2], sys.argv[3]
def find(v):
    if isinstance(v, dict):
        if key in v:
            return v[key]
        for x in v.values():
            r = find(x)
            if r is not None:
                return r
    elif isinstance(v, list):
        for x in v:
            r = find(x)
            if r is not None:
                return r
print(find(state) or 0)
PY
}
# shot <label>: `wheel pane shot` of the pane; prints its size in bytes, or the error.
shot() {
  if w pane shot "$PANE" "$T/shots/$1.png" > "$T/shots/$1.txt" 2>&1 && [ -s "$T/shots/$1.png" ]; then
    stat -f %z "$T/shots/$1.png"
  else
    echo "error: $(tr '\n' ' ' < "$T/shots/$1.txt")"
  fi
}
# wait_shot <label>: retry the shot until it draws, 8 tries (a shot that gets no answer takes 15 s).
wait_shot() {
  for i in $(seq 1 8); do
    out=$(shot "$1-$i")
    case "$out" in error*) sleep 0.5 ;; *) echo "$out"; return 0 ;; esac
  done
  echo "$out"
  return 1
}
reloads() { grep -c "web pane $PANE reloads:" "$T/app.out"; }

wait_eval "$PANE" 'document.readyState + " loads " + window.loads' "complete loads 1" > "$T/ready.txt" || { fail "page never loaded: $(cat "$T/ready.txt")"; exit 1; }
first=$(wait_shot before)
case "$first" in error*) fail "0 the page never drew: $first"; exit 1 ;; *) pass "0 the page drew ($first bytes)" ;; esac

# Case 1
CONTENT=$(pid_of web)
echo "web content process: $CONTENT"
[ "$CONTENT" -gt 0 ] || { fail "1 the app reports no web content process"; exit 1; }
[ "$CONTENT" -gt 0 ] && kill -9 "$CONTENT"
if wait_eval "$PANE" '"loads " + window.loads' "loads 1" > "$T/c1.txt" && out=$(wait_shot c1); then
  pass "1 content process killed: the page is back ($(cat "$T/c1.txt")), shot $out bytes, $(reloads) reload line(s)"
else
  fail "1 content process killed: page $(cat "$T/c1.txt"), shot $out"
fi
grep "web pane $PANE" "$T/app.out" | tail -2

# Case 2
GPU=$(pid_of gpu)
echo "GPU process: $GPU"
[ "$GPU" -gt 0 ] || { fail "2 the app reports no GPU process"; exit 1; }
before=$(reloads)
[ "$GPU" -gt 0 ] && kill -9 "$GPU"
sleep 1
if out=$(wait_shot c2); then pass "2 GPU process killed: shot $out bytes, reload lines $before -> $(reloads)"
else
  fail "2 GPU process killed: shot $out"
  w pane reload "$PANE" > /dev/null 2>&1
  echo "after wheel pane reload: shot $(wait_shot c2r)"
fi
grep "web pane $PANE" "$T/app.out" | tail -2

# Case 3
GPU=$(pid_of gpu)
echo "GPU process to stop: $GPU"
[ "$GPU" -gt 0 ] || { fail "3 the app reports no GPU process"; exit 1; }
before=$(reloads)
STOPPED=$GPU
kill -STOP "$GPU"
# WebKit notices only when a draw waits on it (the hidden window asks for none, a shown pane does
# all the time), so one shot asks; it gives up after about 30 s, its own signal to end the process
# is refused, and the app has 5 s to see that and end it. Wait up to 60 s for it to exit.
shot stalled > /dev/null &
gone=""
for i in $(seq 1 120); do
  ps -p "$GPU" > /dev/null 2>&1 || { gone=$((i / 2)); break; }
  sleep 0.5
done
STOPPED=""
if [ -n "$gone" ]; then pass "3 the stopped GPU process $GPU ended ${gone} s after it stopped answering"
else kill -CONT "$GPU" 2>/dev/null; fail "3 the stopped GPU process $GPU still runs after 60 s"; fi
if out=$(wait_shot c3); then pass "3 GPU process stalled: shot $out bytes, reload lines $before -> $(reloads)"; else fail "3 GPU process stalled: shot $out"; fi
[ "$(reloads)" -eq $((before + 1)) ] || fail "3 reload lines $before -> $(reloads), wanted one more"
grep "web pane $PANE\|GPU process" "$T/app.out" | tail -3

# Case 4
before=$(reloads)
CONTENT=$(pid_of web)
[ "$CONTENT" -gt 0 ] && kill -9 "$CONTENT"
wait_eval "$PANE" '"loads " + window.loads' "loads 1" > /dev/null
AGAIN=$(pid_of web)
[ "$AGAIN" -gt 0 ] && [ "$AGAIN" != "$CONTENT" ] && kill -9 "$AGAIN"
for _ in $(seq 1 20); do grep -q "web pane $PANE stays blank" "$T/app.out" && break; sleep 0.5; done
if grep -q "web pane $PANE stays blank" "$T/app.out" && [ "$(reloads)" -eq $((before + 1)) ]; then
  pass "4 a content process that ends again within 10 s is left blank: content $CONTENT then $AGAIN, reload lines $before -> $(reloads)"
else
  fail "4 content $CONTENT then $AGAIN: reload lines $before -> $(reloads), stays-blank line $(grep -c "stays blank" "$T/app.out")"
fi
grep "web pane $PANE" "$T/app.out" | tail -2

echo "fails: $FAILS (log $T/app.out)"
exit "$FAILS"
