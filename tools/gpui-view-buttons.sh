#!/bin/bash
# Check wheel-phpd.6: the Mac title row's view buttons (ADR-0064) on the hidden GPUI app (never shown,
# never focused) against a throwaway wheeld running the fake agent. The space holds an agent pane and
# two plugins with a `[[view]]` each: board (its badge reads `wheel.needs_you`) and clock (no badge).
# Pins are Agents and board, set through `/views/pins`; presses go through `/title?id=`; frames come
# from `/state` `.title.row`.
# spaces:          +, Agents, board, More, ⌘ at the right end, 34 pt apart; More is a chevron.
# badge:           an agent waiting on a permission puts a count on Agents and a dot on board.
# pinned-active:   board's button shows board lit; every view button and ⌘ keep their frames; a press
#                  on the lit button returns to Spaces.
# unpinned-active: clock, chosen from the list, shows lit in More's frame with the 11 pt arrow on its
#                  corner; the pins keep their frames.
# list-open:       the arrow opens the list: Spaces (default), Agents and board (pinned), clock.
# narrow:          at 520 pt no pin fits: one button in More's frame holds the views glyph, or the
#                  shown view lit, with the arrow; ⌘ keeps its place.
# Pictures: views-<state>.png in $T.
#
#   tools/gpui-view-buttons.sh [path to wheel-gpui]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
GPUI=${1:-$ROOT/clients/gpui/target/debug/wheel-gpui}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${PR_DIR:-/private/tmp/claude/wheel/view-buttons}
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
mkdir -p "$T/support" "$T/logs" "$T/proj/.wheel/plugins/board/views" "$T/proj/.wheel/plugins/clock/views"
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
post() { curl -s -m 10 -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG$1"; }
api() { curl -s -m 10 -H "$AUTH" "http://127.0.0.1:$DEBUG$1"; }

cat > "$T/proj/.wheel/plugins/board/wheel-plugin.toml" <<'TOML'
[plugin]
id = "board"
version = "0.1.0"

[[view]]
id = "main"
title = "Board"
icon = "square.grid.3x3"
script = "views/main.luau"
reads = ["wheel.needs_you"]
badge = "wheel.needs_you"
TOML
cat > "$T/proj/.wheel/plugins/clock/wheel-plugin.toml" <<'TOML'
[plugin]
id = "clock"
version = "0.1.0"

[[view]]
id = "main"
title = "Clock"
icon = "clock"
script = "views/main.luau"
TOML
# board's script reads the feed its badge names, so the two share one subscription with wheeld.
printf 'return { init = function() return {} end, update = function(s) return s end, view = function(_, data) local v = data.feed("wheel.needs_you"); return ui.Text("board view " .. tostring(v and v.count)) end }\n' \
  > "$T/proj/.wheel/plugins/board/views/main.luau"
printf 'return { init = function() return {} end, update = function(s) return s end, view = function() return ui.Text("clock view") end }\n' \
  > "$T/proj/.wheel/plugins/clock/views/main.luau"
SPACE=$(w space new "$T/proj")
AGENT=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane start "$AGENT" agent --agent claude > "$T/start.txt" 2>&1

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$GPUI" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

# row: the title row from /state as "<id> <x> <active> <dot> <badge> <icon>" per chip; menu: the open list.
row() {
  api /state > "$T/state.json"
  python3 - "$T/state.json" <<'PY' 2> /dev/null
import json, sys
s = json.load(open(sys.argv[1]))
for c in s["title"]["row"]:
    print(c["id"], int(c["frame"][0]), int(c["frame"][2]), c["active"], c["dot"], c["badge"], c["icon"])
PY
}
ids() { row | awk '{print $1}' | tr '\n' ' ' | sed 's/ $//'; }
frame() { row | awk -v id="$1" '$1 == id {print $2 "+" $3}'; }
field() { row | awk -v id="$1" -v f="$2" '$1 == id {print $f}'; }
shot() { post "/window/snapshot?path=$T/views-$1.png" > /dev/null; }
until_ids() { for _ in $(seq 1 75); do [ "$(ids)" = "$1" ] && return 0; sleep 0.2; done; return 1; }

for _ in $(seq 1 100); do api /state > /dev/null 2>&1 && break; sleep 0.2; done
post "/views/pins?modes=agents,board/main&count=3" > /dev/null
TABS=$(row | awk '$1 ~ /^tab-/ {printf "%s ", $1}')
WANT="sidebar host ${TABS}new-space view-agents view-board/main more palette settings"
if until_ids "$WANT"; then pass "spaces: the row is $(ids)"; else fail "spaces: the row is '$(ids)', wanted '$WANT'"; fi
X_NEW=$(field new-space 2); X_AG=$(field view-agents 2); X_BO=$(field view-board/main 2); X_MO=$(field more 2); X_PA=$(field palette 2); X_SE=$(field settings 2)
if [ "$((X_AG - X_NEW))-$((X_BO - X_AG))-$((X_MO - X_BO))-$((X_PA - X_MO))-$((X_SE - X_PA))" = "34-34-34-34-34" ]; then pass "spaces: +, Agents, board, More, ⌘, the gear sit 34 pt apart (x $X_NEW $X_AG $X_BO $X_MO $X_PA $X_SE)"
else fail "spaces: the buttons' x: $X_NEW $X_AG $X_BO $X_MO $X_PA $X_SE"; fi
[ "$(field more 7)" = "chevron.down" ] && pass "spaces: More is a chevron" || fail "spaces: More's icon is $(field more 7)"
SPACES_VIEWS="$(frame view-agents) $(frame view-board/main) $(frame more) $(frame palette) $(frame settings)"
shot spaces

# Settings and Add Remote Host are out of the bottom row: the gear is the title row's last button in every
# mode, the sidebar's top row holds its own gear after +, and Add Remote Host is the first host heading's globe.
state_is() { for _ in $(seq 1 50); do api /state > "$T/state.json"; python3 -c "import json,sys; s=json.load(open(sys.argv[1])); sys.exit(0 if ($1) else 1)" "$T/state.json" && return 0; sleep 0.2; done; return 1; }
api /geometry | python3 -c 'import json,sys; g=json.load(sys.stdin); sys.exit(0 if "bottom_buttons" not in g and "settings" in g["title_buttons"] else 1)' \
  && pass "bottom: no Settings or Add Remote Host square in the bottom row; the title row has the gear" || fail "bottom: geometry $(api /geometry | head -c 300)"
post "/title?id=settings" > /dev/null
state_is 's["settings"]["open"]' && pass "title row: the gear opens Settings" || fail "title row: the gear did not open Settings"
post "/settings?action=close" > /dev/null 2>&1
state_is 'not s["settings"]["open"]' || fail "title row: Settings would not close"
post "/sidebar?open=true&quiet=1" > /dev/null
state_is 's["sidebar"]["shown"] and s["sidebar"]["top"]["settings"][0] > s["sidebar"]["top"]["new"][0]' && pass "sidebar: the gear sits after + in the top row" || fail "sidebar: top row $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["sidebar"].get("top"))' "$T/state.json")"
post "/sidebarpress?id=settings" > /dev/null
state_is 's["settings"]["open"]' && pass "sidebar: the gear opens Settings" || fail "sidebar: the gear did not open Settings"
post "/settings?action=close" > /dev/null 2>&1
state_is 'not s["settings"]["open"]' || fail "sidebar: Settings would not close"
post "/sidebarpress?id=add-host" > /dev/null
state_is '(s["window_info"]["name_edit"] or {}).get("target") == "server"' && pass "sidebar: Add Remote Host opens its panel" || fail "sidebar: the panel: $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["window_info"]["name_edit"])' "$T/state.json")"
post "/rename?kind=server&action=cancel" > /dev/null
post "/sidebar?open=false&quiet=1" > /dev/null

# badge: the agent asks for a permission. `agent send` waits for the turn, which waits on the answer.
w agent send "$AGENT" permission > /dev/null 2>&1 &
PIDS+=($!)
for _ in $(seq 1 75); do [ "$(field view-agents 6)" = "1" ] && [ "$(field view-board/main 5)" = "True" ] && break; sleep 0.2; done
if [ "$(field view-agents 6)" = "1" ] && [ "$(field view-agents 5)" = "True" ]; then pass "badge: Agents carries a count of 1 while the agent waits"
else fail "badge: Agents' button: $(row | grep '^view-agents')"; fi
if [ "$(field view-board/main 5)" = "True" ]; then pass "badge: board carries its wheel.needs_you badge ($(row | grep '^view-board'))"
else fail "badge: board's button: $(row | grep '^view-board'); app log: $(grep -i 'badge' "$T/app.out" | tail -3)"; fi
[ "$SPACES_VIEWS" = "$(frame view-agents) $(frame view-board/main) $(frame more) $(frame palette) $(frame settings)" ] && pass "badge: no button moved" || fail "badge: the buttons moved"
shot badge

# pinned-active.
post "/title?id=view-board/main" > /dev/null
if until_ids "view-agents view-board/main more palette settings"; then pass "pinned-active: the row is $(ids)"; else fail "pinned-active: the row is '$(ids)'"; fi
[ "$(field view-board/main 4)" = "True" ] && [ "$(field view-agents 4)" = "False" ] && pass "pinned-active: board is lit, Agents is not" || fail "pinned-active: $(row)"
[ "$SPACES_VIEWS" = "$(frame view-agents) $(frame view-board/main) $(frame more) $(frame palette) $(frame settings)" ] && pass "pinned-active: every view button and ⌘ kept its frame" \
  || fail "pinned-active: frames $(frame view-agents) $(frame view-board/main) $(frame more) $(frame palette) $(frame settings), were $SPACES_VIEWS"
[ "$(bottom)" = "$BOTTOM_SPACES" ] && pass "pinned-active: Settings and Add Remote Host keep their frames in a view" || fail "pinned-active: bottom $(bottom), were $BOTTOM_SPACES"
shot pinned-active
post "/title?id=view-board/main" > /dev/null
if until_ids "$WANT"; then pass "pinned-active: the lit button returns to Spaces"; else fail "pinned-active: after the second press the row is '$(ids)'"; fi

# board's script ended with its view; its button still reads the feed they shared.
w perm answer "$AGENT" allow > "$T/answer.txt" 2>&1
for _ in $(seq 1 75); do [ "$(field view-board/main 5)" = "False" ] && break; sleep 0.2; done
[ "$(field view-board/main 5)" = "False" ] && [ "$(field view-agents 5)" = "False" ] && pass "badge: answering the request clears board's badge after its view ended" \
  || fail "badge: after the answer: $(row | grep '^view-'); answer: $(cat "$T/answer.txt")"
w agent send "$AGENT" permission > /dev/null 2>&1 &
PIDS+=($!)
for _ in $(seq 1 75); do [ "$(field view-board/main 5)" = "True" ] && break; sleep 0.2; done
[ "$(field view-board/main 5)" = "True" ] && pass "badge: a new request badges board again" || fail "badge: board after a new request: $(row | grep '^view-board')"

# unpinned-active, chosen from the list.
post "/title?id=more" > /dev/null
post "/titlemenu?action=select&item=mode:clock/main" > /dev/null
if until_ids "view-agents view-board/main view-clock/main more-arrow palette settings"; then pass "unpinned-active: the row is $(ids)"; else fail "unpinned-active: the row is '$(ids)'"; fi
[ "$(frame view-clock/main)" = "$(echo "$SPACES_VIEWS" | awk '{print $3}')" ] && pass "unpinned-active: clock shows lit in More's frame ($(frame view-clock/main))" || fail "unpinned-active: clock at $(frame view-clock/main)"
MX=$(echo "$SPACES_VIEWS" | awk '{split($3, a, "+"); print a[1] + 28 - 11 "+11"}')
[ "$(frame more-arrow)" = "$MX" ] && pass "unpinned-active: the arrow sits on the corner ($(frame more-arrow))" || fail "unpinned-active: the arrow at $(frame more-arrow), wanted $MX"
[ "$(frame view-agents) $(frame view-board/main)" = "$(echo "$SPACES_VIEWS" | awk '{print $1, $2}')" ] && pass "unpinned-active: the pins kept their frames" || fail "unpinned-active: the pins moved"
shot unpinned-active

# list-open.
post "/title?id=more-arrow" > /dev/null
sleep 0.3
api /state > "$T/state.json"
LIST=$(python3 -c 'import json,sys; m=json.load(open(sys.argv[1]))["title"]["menu"] or {}; print(m.get("kind"), " ".join("%s:%s" % (r["id"], r.get("detail")) for r in m.get("rows", [])))' "$T/state.json")
if [ "$LIST" = "mode mode:spaces:default mode:agents:pinned mode:board/main:pinned mode:clock/main:None" ]; then pass "list-open: $LIST"
else fail "list-open: $LIST"; fi
shot list-open
post "/titlemenu?action=close" > /dev/null

# narrow.
post "/window/size?w=520&h=600" > /dev/null
sleep 0.6
if until_ids "view-clock/main more-arrow palette settings"; then pass "narrow: a shown view: $(ids)"; else fail "narrow: a shown view: '$(ids)'"; fi
NARROW_ONE=$(frame view-clock/main)
shot narrow-view
post "/title?id=view-clock/main" > /dev/null
WANT_N="sidebar host $(row | awk '$1 ~ /^tab-/ {printf "%s ", $1}')new-space more more-arrow palette settings"
if until_ids "$WANT_N"; then pass "narrow: Spaces: $(ids)"; else fail "narrow: Spaces: '$(ids)'"; fi
[ "$(field more 7)" = "square.grid.2x2" ] && pass "narrow: the one button holds the views glyph" || fail "narrow: its icon is $(field more 7)"
[ "$(frame more)" = "$NARROW_ONE" ] && pass "narrow: the one button keeps its frame across modes ($NARROW_ONE)" || fail "narrow: $(frame more) in Spaces, $NARROW_ONE in the view"
[ "$(field more 5)" = "True" ] && pass "narrow: it carries the pins' badges as a dot" || fail "narrow: no dot: $(row | grep '^more ')"
shot narrow

# Keys and Settings (wheel-phpd.7): ⌥⌘1 Spaces, ⌥⌘2 to ⌥⌘9 the pins in order, the shown view's key back.
post "/window/size?w=1200&h=720" > /dev/null
sleep 0.6
mode() { api /state | python3 -c 'import json,sys; print(json.load(sys.stdin)["title"]["mode"])'; }
key() { post "/key?keys=$(printf %s "$1" | sed 's/+/%2B/g')" > /dev/null; sleep 0.3; }
until_mode() { for _ in $(seq 1 25); do [ "$(mode)" = "$1" ] && return 0; sleep 0.2; done; return 1; }
key opt+cmd+3; until_mode board/main && pass "keys: ⌥⌘3 shows the second pin, board" || fail "keys: ⌥⌘3 left the mode at $(mode)"
key opt+cmd+3; until_mode spaces && pass "keys: ⌥⌘3 again returns to Spaces" || fail "keys: the second ⌥⌘3 left the mode at $(mode)"
key opt+cmd+2; until_mode agents && pass "keys: ⌥⌘2 shows the first pin, Agents" || fail "keys: ⌥⌘2 left the mode at $(mode)"
key opt+cmd+1; until_mode spaces && pass "keys: ⌥⌘1 shows Spaces" || fail "keys: ⌥⌘1 left the mode at $(mode)"
post "/views/move?mode=clock/main&to=pinned&index=0" > /dev/null
PINS=$(api /state | python3 -c 'import json,sys; print(",".join(json.load(sys.stdin)["modes"]["pins"]["pins"]))')
[ "$PINS" = "clock/main,agents,board/main" ] && pass "settings: a view dropped at the top of Pinned is the first pin ($PINS)" || fail "settings: pins $PINS"
key opt+cmd+2; until_mode clock/main && pass "keys: ⌥⌘2 now shows clock" || fail "keys: ⌥⌘2 after the move left the mode at $(mode)"
key opt+cmd+1; until_mode spaces || fail "keys: ⌥⌘1 did not return"
post "/palette?action=open" > /dev/null
post "/palette?action=type&text=Show%20Clock" > /dev/null
ROWS=$(api /state | python3 -c 'import json,sys; print(" ".join(json.load(sys.stdin)["palette"]["rows"]))')
case " $ROWS " in *" action:mode-clock/main "*) pass "palette: Show Clock is a row ($ROWS)" ;; *) fail "palette: rows $ROWS" ;; esac
post "/palette?action=close" > /dev/null
post "/settings?action=open" > /dev/null
post "/settings?action=tab&tab=general" > /dev/null
sleep 0.5
shot settings-pinned
post "/views/move?mode=board/main&to=more" > /dev/null
post "/views/pins?count=0" > /dev/null
sleep 0.4
shot settings-count-0
post "/settings?action=close" > /dev/null
if until_ids "sidebar host $(row | awk '$1 ~ /^tab-/ {printf "%s ", $1}')new-space more palette settings"; then pass "count 0: the row holds only More ($(ids))"; else fail "count 0: the row is '$(ids)'"; fi
key opt+cmd+2; [ "$(mode)" = spaces ] && pass "count 0: ⌥⌘2 does nothing" || fail "count 0: ⌥⌘2 showed $(mode)"
post "/views/move?mode=clock/main&to=more" > /dev/null
post "/views/move?mode=agents&to=more" > /dev/null
post "/views/pins?count=3" > /dev/null
post "/settings?action=open" > /dev/null
sleep 0.4
shot settings-empty
post "/settings?action=close" > /dev/null
post "/views/move?mode=agents&to=pinned&index=0" > /dev/null
post "/views/move?mode=clock/main&to=pinned&index=1" > /dev/null
PINS=$(api /state | python3 -c 'import json,sys; print(",".join(json.load(sys.stdin)["modes"]["pins"]["pins"]))')
[ "$PINS" = "agents,clock/main" ] && pass "settings: a view dropped under the last pin is pinned last ($PINS)" || fail "settings: pins $PINS"

# Reconnect (wheel-phpd.11): board's script and its badge read one wheeld forward. With board shown,
# wheeld stops and starts again; afterwards a request and its answer reach both the view's text and
# board's badge.
post "/views/pins?modes=agents,board/main&count=3" > /dev/null
w perm answer "$AGENT" allow > /dev/null 2>&1
post "/title?id=view-board/main" > /dev/null
until_mode board/main || fail "reconnect: board did not show: $(mode)"
BOARD="view:$SPACE/board/main"
view_text() { post "/plugin?pane=$BOARD&action=state" | grep -o 'board view [a-z0-9]*' | head -1; }
until_text() { for _ in $(seq 1 75); do [ "$(view_text)" = "$1" ] && return 0; sleep 0.2; done; return 1; }
until_badge() { for _ in $(seq 1 75); do [ "$(field view-board/main 5)" = "$1" ] && return 0; sleep 0.2; done; return 1; }
until_text "board view nil" || until_text "board view 0" || fail "reconnect: before, the view reads '$(view_text)'"
BEFORE=$(view_text)
link() { api /state | python3 -c 'import json,sys; print(json.load(sys.stdin)["connection"])'; }
until_link() { for _ in $(seq 1 100); do [ "$(link)" "$1" connected ] && return 0; sleep 0.2; done; return 1; }
kill "${PIDS[0]}"; wait "${PIDS[0]}" 2>/dev/null
until_link != || fail "reconnect: the app did not see wheeld go"
env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS[0]=$!
until_link = || fail "reconnect: the app did not connect again ($(link))"
until_mode board/main && pass "reconnect: board is still shown after wheeld came back" || fail "reconnect: the mode is $(mode)"
w agent send "$AGENT" permission > /dev/null 2>&1 &
PIDS+=($!)
until_text "board view 1" && pass "reconnect: the view's script reads the new request ($BEFORE -> $(view_text))" || fail "reconnect: the view reads '$(view_text)'"
until_badge True && pass "reconnect: board's badge shows it too" || fail "reconnect: board's button: $(row | grep '^view-board')"
w perm answer "$AGENT" allow > /dev/null 2>&1
until_badge False && pass "reconnect: the answer clears board's badge" || fail "reconnect: the badge after the answer: $(row | grep '^view-board')"
until_text "board view 0" || until_text "board view nil" && pass "reconnect: and the view's text ($(view_text))" || fail "reconnect: the view after the answer reads '$(view_text)'"

grep -E "view badge|view pins" "$T/app.out" | head -4
echo "pictures: $T/views-*.png"
echo "$FAILS failed"
exit "$FAILS"
