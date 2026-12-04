#!/bin/bash
# Check wheel-phpd.4: a pane script's scaleEffect and magnifyGesture on the Mac (GPUI).
# A throwaway wheeld running the fake agent and the hidden GPUI app (never shown, never focused).
# A plugin pane draws a card holding a live AgentChat of the agent pane beside it, with
# {scaleEffect = {scale = zoom, anchor = "topLeading"}} and {magnifyGesture = {type = "zoomed"}}.
# Each pinch step goes through the window as gpui_macos hands a real one (/pinch); each press is a
# real AppKit mouse event (/pane/click x= y=); the text goes in as typed keys (/type).
# Case 1: a pinch raises {magnification, ended} on every change and at its end, and the script's zoom
#         follows: 3 steps of -0.2 end at 0.512, and the card's embed shows at that scale's drawn step
#         (2^(-23/24) = 0.5146, in_window.scale) at the anchor, its size scaled. The pinch ends with the
#         pointer outside the shrunken card, and its end still reaches the script.
# Case 2: the scaled AgentChat takes input where it shows: a press on its composer (inside the
#         scaled rect, outside where it would be unscaled) gives it the keyboard, and typed text
#         lands in the agent's draft.
# Case 3: a press where the composer would be unscaled, now outside the card, does not focus it.
# Pictures: scale-1.png (before), scale-0.51.png (after) in $T.
#
#   tools/gpui-scale-magnify.sh [path to wheel-gpui]
#   default: clients/gpui/target/debug/wheel-gpui
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/scale-magnify}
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
mkdir -p "$T/support" "$T/logs" "$T/proj/.wheel/plugins/zoom/panes"
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
api() { curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG$1"; }
post() { curl -s -m 10 -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }

SPACE=$(w space new "$T/proj")
AGENT=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$AGENT" agent --agent claude > "$T/start.txt" 2>&1
cat > "$T/proj/.wheel/plugins/zoom/wheel-plugin.toml" <<'TOML'
[plugin]
id = "zoom"
version = "0.1.0"

[[pane]]
id = "zoom"
title = "Zoom"
script = "panes/zoom.luau"
TOML
cat > "$T/proj/.wheel/plugins/zoom/panes/zoom.luau" <<LUAU
local function init(previous) return previous or { zoom = 1, raises = {} } end
local function update(state, msg)
    if msg.type == "zoomed" then
        state.base = state.base or state.zoom
        state.zoom = state.base * msg.magnification
        table.insert(state.raises, { magnification = msg.magnification, ended = msg.ended })
        if msg.ended then state.base = nil end
    end
    return state
end
local function view(state, data)
    return ui.Column{
        ui.Text("zoom " .. string.format("%.3f", state.zoom)),
        ui.Column{ ui.AgentChat{ pane = "$AGENT", height = 300 },
            modifiers = { { frame = { width = 360 } }, { scaleEffect = { scale = state.zoom, anchor = "topLeading" } }, { magnifyGesture = { type = "zoomed" } } } },
        align = "start",
    }
end
return { init = init, update = update, view = view }
LUAU
ZOOM=$(w pane split "$AGENT" right)
w pane kind "$ZOOM" plugin --plugin zoom --plugin-pane zoom > "$T/kind.txt" 2>&1
echo "space $SPACE: agent pane $AGENT, zoom pane $ZOOM"

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# embed: "<x> <y> <w> <h> <scale>" of the AgentChat as it shows in the window, from /state.
embed() {
  post "/plugin?pane=$ZOOM&action=state" > "$T/state.json"
  python3 - "$T/state.json" "$ZOOM" <<'PY' 2> /dev/null
import json, sys
s = json.load(open(sys.argv[1]))
p = (s.get("panes") or {}).get(sys.argv[2]) or {}
def find(v):
    if isinstance(v, dict):
        if v.get("component") == "AgentChat" and v.get("in_window"): return v
        for x in v.values():
            r = find(x)
            if r: return r
    elif isinstance(v, list):
        for x in v:
            r = find(x)
            if r: return r
for root in (p, s):
    e = find(root)
    if e:
        r = e["in_window"]["rect"]
        print("%.1f %.1f %.1f %.1f %.4f %s" % (r[0], r[1], r[2], r[3], e["in_window"]["scale"], e.get("focused")))
        break
PY
}
plugin() { post "/plugin?pane=$ZOOM&action=state" > "$T/plugin.json"; cat "$T/plugin.json"; }

for _ in $(seq 1 100); do
  E=$(embed)
  case "$E" in *" "*) [ "$(echo "$E" | awk '{print ($3 > 100)}')" = 1 ] && break ;; esac
  sleep 0.2
done
echo "embed at zoom 1: $E"
[ -n "$E" ] || { fail "the AgentChat embed never drew: $(head -c 400 "$T/state.json")"; exit 1; }
read -r X0 Y0 W0 H0 S0 _ <<< "$E"
post "/window/snapshot?path=$T/scale-1.png" > /dev/null

# Case 1: pinch in three steps of -0.2 and end.
PX=$(python3 -c "print($X0 + $W0 / 2)"); PY=$(python3 -c "print($Y0 + $H0 / 2)")
post "/pinch?x=$PX&y=$PY&delta=-0.2&phase=start" > "$T/pinch1.json"
post "/pinch?x=$PX&y=$PY&delta=-0.2&phase=move" > "$T/pinch2.json"
post "/pinch?x=$PX&y=$PY&delta=-0.2&phase=move" > "$T/pinch3.json"
EX=$(python3 -c "print($X0 + $W0 - 5)"); EY=$(python3 -c "print($Y0 + $H0 - 5)")
post "/pinch?x=$EX&y=$EY&delta=0&phase=end" > "$T/pinch4.json"
sleep 1
plugin > /dev/null
RAISES=$(python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); st=json.loads(s.get("state") or "{}"); print(json.dumps(st.get("raises")), "%.4f" % st.get("zoom", 0))' "$T/plugin.json" 2>&1)
echo "raises and zoom: $RAISES"
ZOOMED=$(echo "$RAISES" | awk '{print $NF}')
if [ "$ZOOMED" = "0.5120" ]; then pass "1 the script's zoom followed the pinch to $ZOOMED ($RAISES)"; else fail "1 zoom after the pinch: $RAISES (wanted 0.5120)"; fi
case "$RAISES" in *'"ended": true'*) pass "1 the end was raised" ;; *) fail "1 no raise ended the pinch: $RAISES" ;; esac
grep -c "magnify" "$T/app.out" > /dev/null 2>&1
for _ in $(seq 1 50); do
  E=$(embed); S=$(echo "$E" | awk '{print $5}')
  [ -n "$S" ] && [ "$S" != "1.0000" ] && break
  sleep 0.2
done
read -r X1 Y1 W1 H1 S1 _ <<< "$E"
echo "embed after the pinch: $E"
if python3 -c "import sys; x0,y0,w0,x1,y1,w1,s=$X0,$Y0,$W0,$X1,$Y1,$W1,$S1; sys.exit(0 if abs(s - 2 ** (-23 / 24)) < 1e-4 and abs(w1 - w0 * s) < 1 else 1)"; then
  pass "1 the AgentChat shows at scale $S1: ${W1}x${H1} at ($X1,$Y1), was ${W0}x${H0} at ($X0,$Y0)"
else fail "1 the AgentChat after the pinch: $E (before: $X0 $Y0 $W0 $H0)"; fi
post "/window/snapshot?path=$T/scale-0.51.png" > /dev/null

# Case 2: press the composer where it shows (8% up from the scaled embed's bottom), type, read the draft.
CX=$(python3 -c "print($X1 + $W1 / 2)"); CY=$(python3 -c "print($Y1 + $H1 * 0.92)")
post "/pane/click?x=$CX&y=$CY" > "$T/click.json"
sleep 0.5
E=$(embed)
case "$E" in *True) pass "2 a press at ($CX,$CY) inside the scaled AgentChat gave it the keyboard: $(cat "$T/click.json")" ;;
  *) fail "2 a press at ($CX,$CY) left the keyboard elsewhere: $E; click $(cat "$T/click.json")" ;; esac
post "/type?text=scaled%20hello" > "$T/type.json"
sleep 0.5
api /state > "$T/state2.json"
post "/plugin?pane=$ZOOM&action=state" > "$T/state2.json"
if grep -q "scaled hello" "$T/state2.json"; then pass "2 typed text reached the scaled composer's draft"
else fail "2 typed text not in any draft: $(grep -o '"draft[^,]*' "$T/state2.json" | head -5)"; fi

# Case 3: a press where the composer would be unscaled is outside the card now.
post "/pane/click?pane=$AGENT" > /dev/null
sleep 0.3
UX=$(python3 -c "print($X0 + $W0 * 0.9)"); UY=$(python3 -c "print($Y0 + $H0 * 0.92)")
post "/pane/click?x=$UX&y=$UY" > "$T/click3.json"
sleep 0.5
E=$(embed)
case "$E" in *True) fail "3 a press at ($UX,$UY), outside the scaled card, focused the AgentChat: $E" ;;
  *) pass "3 a press at ($UX,$UY), where it would be unscaled, left the AgentChat unfocused" ;; esac

grep "magnify" "$T/app.out" | head -6
echo "pictures: $T/scale-1.png $T/scale-0.51.png"
echo "$FAILS failed"
exit "$FAILS"
