#!/bin/bash
# Check wheel-056p4: the text of a plugin pane's page is selected by dragging over it. A throwaway wheeld and the
# hidden GPUI app (never shown, never focused); the drags are the debug server's /pane/click events.
# Case 1: a drag inside one Text selects part of it.
# Case 2: a drag over two Texts and a Button label selects all three, lines joined by a newline, and presses nothing.
# Case 3: a plain click on the Button presses it and leaves nothing selected.
# Case 4: a drag over a `textSelection = false` Text selects nothing.
# Case 6: a date field copies as it reads, and the red mark naming a failed modifier can be selected.
# Case 5: a short drag on a Text with a LongPressGesture, released before its second is up, raises no long press.
#
#   tools/plugin-text-select.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PT_DIR:-/private/tmp/claude/wheel/plugin-text-select}
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
PORT=$(free_port)
DEBUG=$(free_port)
PIDS=()
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT

rm -rf "$T"
P="$T/proj/.wheel/plugins/sel"
mkdir -p "$T/support" "$T/logs" "$T/home" "$P/panes"
: > "$T/machine.toml"
echo '{}' > "$T/usage.json"
printf '[plugin]\nid = "sel"\nversion = "0.1.0"\n\n[[pane]]\nid = "main"\ntitle = "Selection"\nscript = "panes/main.luau"\n' > "$P/wheel-plugin.toml"
cat > "$P/panes/main.luau" <<'LUA'
return {
    init = function() return { presses = 0, held = 0 } end,
    update = function(state, event) if event.type == "go" then state.presses += 1 end
        if event.type == "held" then state.held += 1 end end,
    view = function(state)
        return ui.Column({ children = {
            ui.Text("alpha words here"),
            ui.Text("second line"),
            ui.Button({ child = ui.Text("Press me"), action = { type = "go" } }),
            ui.Text("presses " .. state.presses),
            ui.Text({ text = "locked words", modifiers = { { textSelection = false } } }),
            ui.Text({ text = "hold these words", modifiers = { { simultaneousGesture = { LongPressGesture = { minimumDuration = 1, onEnded = { type = "held" } } } } } }),
            ui.DateTimeInput({ value = "2026-12-22", enableDate = true }),
            ui.Text({ text = "a long line that the red mark is drawn over", modifiers = { { padding = "wrong" } } }),
        }, align = "start" })
    end,
}
LUA

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" --usage-fixture "$T/usage.json" > "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

SPACE=$(w space new --dir "$T/proj")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane kind "$PANE" plugin --plugin sel --plugin-pane main > /dev/null

env -u WHEEL_SPACE -u WHEEL_PANE HOME="$T/home" WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

PORT=$PORT DEBUG=$DEBUG PANE=$PANE TOKEN=$(cat "$T/support/token") python3 - <<'PY'
import json, os, sys, time, urllib.parse, urllib.request
base, pane = f"http://127.0.0.1:{os.environ['DEBUG']}", os.environ["PANE"]
auth = {"Authorization": "Bearer " + os.environ["TOKEN"]}

def post(path, **query):
    url = f"{base}{path}?{urllib.parse.urlencode(query)}"
    return urllib.request.urlopen(urllib.request.Request(url, method="POST", headers=auth), timeout=5).read().decode()

def plugin(action, **query):
    return json.loads(post("/plugin", pane=pane, action=action, **query))

def box(words):
    for _ in range(100):
        try:
            found = plugin("text", value=words).get("text")
            if found: return found
        except OSError:
            pass
        time.sleep(0.2)
    sys.exit(f"FAIL {words!r} was never drawn")

def event(kind, x, y):
    post("/pane/click", x=x, y=y, **({"kind": kind} if kind else {}))
    time.sleep(0.15)

def drag(a, b):
    event("down", *a); event("drag", *b); event("up", *b)
    return plugin("state")

fails = 0
def check(name, ok, got):
    global fails
    fails += not ok
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {got!r}"))

def count(state, name):
    held = state["state"]
    return (json.loads(held) if isinstance(held, str) else held)[name]

left = lambda b: (b["x"] + 1, b["y"] + b["h"] / 2)
right = lambda b: (b["x"] + b["w"] + 3, b["y"] + b["h"] / 2)
first, second, button = box("alpha words here"), box("second line"), box("Press me")

got = drag(left(first), (first["x"] + first["w"] / 2, first["y"] + first["h"] / 2))["selected"]
check("part of one text", bool(got) and "alpha words here".startswith(got) and got != "alpha words here", got)
state = drag(left(first), right(button))
check("three texts, one of them a button label", state["selected"] == "alpha words here\nsecond line\nPress me", state["selected"])
check("the drag pressed nothing", count(state, "presses") == 0, state["state"])
event(None, *right(button))
state = plugin("state")
check("a click presses the button", count(state, "presses") == 1, state["state"])
check("and selects nothing", state["selected"] is None, state["selected"])
locked = box("presses 1")
got = drag((locked["x"] + 1, locked["y"] + locked["h"] * 1.5), (locked["x"] + 60, locked["y"] + locked["h"] * 1.5))["selected"]
check("textSelection = false", got is None, got)
hold = box("hold these words")
y = hold["y"] + hold["h"] / 2
drag((hold["x"] + 1, y), (hold["x"] + 9, y))
time.sleep(1.5)
state = plugin("state")
check("a released drag raises no long press", count(state, "held") == 0, state["state"])
month, year = box("12"), box("2026")
got = drag(left(month), right(year))["selected"]
check("a date field copies as it reads", got == "12/22/2026", got)
mark = box("\u26a0\ufe0e padding")
got = drag(left(mark), right(mark))["selected"]
check("the mark naming a failed modifier", got == "\u26a0\ufe0e padding", got)
sys.exit(1 if fails else 0)
PY
