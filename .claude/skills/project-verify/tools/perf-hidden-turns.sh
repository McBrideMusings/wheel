#!/usr/bin/env bash
# § Performance: what agents working in hidden spaces cost the window on screen. SPACES spaces
# (default 6), each an agent pane; RUNNING of them (default 5, never the last) hold a turn whose
# tool runs for 300 s (the fake agent's "work slowly 300"), so their live line and tool row are
# running. The last space is on screen and idle. Records 4 s of idle and four sidebar toggles
# (POST /sidebar?open=toggle, 0.8 s apart) with POST /metrics, every POST with quiet=1, and keeps
# a window shot with the sidebar open and closed. A hidden space's running turn must not animate:
# idle main-thread CPU stays where it is with no turn running, and no pane of a hidden space draws
# its body. Then ROUNDS rounds of switches with the sidebar open and closed, each checking that the
# sidebar lists every space and the window shows the space tapped. Limits are in project-perf.
# WHEEL_SHOTS=<dir> keeps the shots and the table as perf-hidden-turns.txt.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SPACES="${SPACES:-6}"
RUNNING="${RUNNING:-5}"
# The last space is on screen and idle, so at most SPACES - 1 turns run.
[ "$RUNNING" -lt "$SPACES" ] || RUNNING=$((SPACES - 1))
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
for s in $(seq 1 "$SPACES"); do
  mkdir -p "$SCR/proj$s"
  S="$(w space new --dir "$SCR/proj$s")"
  [ "$s" = 1 ] && FIRST_SPACE="$S"
  ALL+=("$S")
  A="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
  w pane start "$A" agent >/dev/null
  if [ "$s" -le "$RUNNING" ] && [ "$s" -lt "$SPACES" ]; then
    (w agent send "$A" "work slowly 300" >/dev/null 2>&1 &)
  else
    w agent send "$A" "hello" >/dev/null
  fi
done

launch_app
check "the app connects" wait_st '.connection == "connected" and (.window_info.windows.windows | length) == 1' 30
app_post "/window/size?w=1400&h=900" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 8

app_post "/metrics?action=start" >/dev/null; sleep 4; IDLE="$(app_post "/metrics?action=stop")"
# The working marks the sidebar rows draw for the hidden spaces are on screen and turn; with the
# working rank's mark turned off, what is left is the hidden spaces' own work.
(unset WHEEL_PANE WHEEL_SPACE; w config set status.dots needs_you,stopped,idle --machine >/dev/null)
sleep 2
app_post "/metrics?action=start" >/dev/null; sleep 4; HIDDEN="$(app_post "/metrics?action=stop")"
(unset WHEEL_PANE WHEEL_SPACE; w config set status.dots needs_you,stopped,working,idle --machine >/dev/null)
sleep 2
# The panes of a hidden space that drew a body while the recording ran: none may.
SHOWN_PANES="$(st -c --arg s "$S" '[.spaces[] | select(.id == $s) | .panes[]]')"
hidden_bodies() { jq -r --argjson shown "$SHOWN_PANES" '[.bodies | keys[] | select(. as $p | $shown | index($p) | not)] | join(" ")' <<<"$1"; }
IDLE_HIDDEN="$(hidden_bodies "$IDLE")"
MARKS_HIDDEN="$(hidden_bodies "$HIDDEN")"

# A space with a running turn on screen: its arcs turn without the window drawing for them.
app_post "/focus?space=$FIRST_SPACE&quiet=1" >/dev/null
sleep 4
app_post "/metrics?action=start" >/dev/null; sleep 4; TURNING="$(app_post "/metrics?action=stop")"
app_post "/window/snapshot?frame=1&path=$SHOTS/hidden-turns-arcs.png" >/dev/null
ARCS="$(st '.spinners.snapshot | length')"
st -c '{spinners, scale: .window_info.scale, panes: [.spaces[] | select(.id == $s) | .panes[]]}' --arg s "$FIRST_SPACE" >"$SHOTS/hidden-turns-arcs.json"
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 4

app_post "/metrics?action=start" >/dev/null
for _ in 1 2 3 4; do app_post "/sidebar?open=toggle&quiet=1" >/dev/null; sleep 0.8; done
SIDEBAR="$(app_post "/metrics?action=stop")"
app_post "/sidebar?open=true&quiet=1" >/dev/null; sleep 1
OPEN_ROWS="$(st '.sidebar.rows | length')"
app_post "/window/snapshot?frame=1&path=$SHOTS/hidden-turns-sidebar-open.png" >/dev/null
OPEN_ARCS="$(st '.spinners.snapshot | length')"
app_post "/sidebar?open=false&quiet=1" >/dev/null; sleep 1
app_post "/window/snapshot?frame=1&path=$SHOTS/hidden-turns-sidebar-closed.png" >/dev/null

# ROUNDS rounds of a switch with the sidebar open, then the sidebar closed and another space shown
# (POST /focus, as the title row's switcher does): each must leave every space in the sidebar and
# the tapped space on screen.
ROUNDS="${ROUNDS:-8}"
WRONG=0
SEEN=()
for r in $(seq 1 "$ROUNDS"); do
  a="${ALL[$(( (2 * r) % SPACES ))]}"; b="${ALL[$(( (2 * r + 1) % SPACES ))]}"
  app_post "/sidebar?open=true&quiet=1" >/dev/null; sleep 0.8
  app_post "/spacetap?space=$a&quiet=1" >/dev/null; sleep 0.8
  rows="$(st '.sidebar.rows | length')"; shown="$(st .active)"
  app_post "/sidebar?open=false&quiet=1" >/dev/null; sleep 0.8
  app_post "/focus?space=$b&quiet=1" >/dev/null; sleep 1.5
  shown2="$(st .active)"
  SEEN+=("$rows")
  if [ "$rows" -ne "$SPACES" ] || [ "$shown" != "$a" ] || [ "$shown2" != "$b" ]; then WRONG=$((WRONG + 1)); echo "round $r: $rows rows, showed $shown for $a, $shown2 for $b"; fi
done
echo "sidebar rows per round: ${SEEN[*]}"

field() { jq -r "$2" <<<"$1"; }
TABLE="$(
  echo "perf hidden turns: $SPACES spaces, $RUNNING hidden ones with a running turn"
  printf '%-34s %10s %10s\n' "" "idle 4 s" "4 sidebar"
  for m in "main thread CPU (ms):.main_cpu_ms | floor" "frames:.frames" "frame time mean (ms):.frame_ms.mean * 10 | floor / 10" "frames over 34 ms:.frame_ms.over_34ms"; do
    printf '%-34s %10s %10s\n' "${m%%:*}" "$(field "$IDLE" "${m#*:}")" "$(field "$SIDEBAR" "${m#*:}")"
  done
)"
TABLE="$TABLE
idle 4 s, working marks off: main thread $(field "$HIDDEN" '.main_cpu_ms | floor') ms
idle 4 s, a running turn on screen: $(field "$TURNING" '.frames') frames, main thread $(field "$TURNING" '.main_cpu_ms | floor') ms, $ARCS arcs; $OPEN_ARCS with the sidebar open on an idle space"
echo "$TABLE"
echo "$TABLE" >"$SHOTS/perf-hidden-turns.txt"
echo "shots: $SHOTS/hidden-turns-sidebar-open.png $SHOTS/hidden-turns-sidebar-closed.png"
check "the sidebar lists every space ($OPEN_ROWS rows)" test "$OPEN_ROWS" -eq "$SPACES"
check "idle 4 s with hidden running turns, their working arcs turning: main thread under 400 ms" test "$(field "$IDLE" '.main_cpu_ms | floor')" -le 400
check "idle 4 s with hidden running turns, working marks off: main thread under 250 ms" test "$(field "$HIDDEN" '.main_cpu_ms | floor')" -le 250
check "idle 4 s: no pane of a hidden space drew its body (${IDLE_HIDDEN:-none} did)" test -z "$IDLE_HIDDEN"
check "idle 4 s, working marks off: no pane of a hidden space drew its body (${MARKS_HIDDEN:-none} did)" test -z "$MARKS_HIDDEN"
check "a running turn on screen shows its pane header's arc ($ARCS)" test "${ARCS:-0}" -ge 1
check "the open sidebar shows an arc for each hidden running turn ($OPEN_ARCS)" test "${OPEN_ARCS:-0}" -ge "$RUNNING"
check "idle 4 s with a running turn on screen: at most 12 frames ($(field "$TURNING" '.frames'))" test "$(field "$TURNING" '.frames')" -le 12
check "each of $ROUNDS switch rounds lists every space and shows the space asked for ($WRONG did not)" test "$WRONG" -eq 0
finish
