#!/bin/bash
# The wheelhouse plugin panes in the hidden GPUI app (never shown, never focused) against a throwaway wheeld, one after
# another in one pane: Issues, Implement, Swarm, Project, Repo, PRs, Diff and Queue. Each pane must draw its page (no
# "Reading …" line left), take one event the way a person would (a keystroke in its field or a press), show what the
# event changed, and run no whole `view` for it (perf.renders unchanged: the pane is bound with ui.state). A snapshot
# of each pane goes to $SHOTS/wheelhouse-<pane>.png.
#
# Needs `cargo build -p wheeld -p wheel-cli -p wheelhouse` and `python3 clients/gpui/tools/build.py dev`. Reads GitHub
# through the wheelhouse backend for Issues and PRs (read only: no event here creates, closes or merges anything).
#   wheelhouse-panes-app.sh [project dir, default this checkout] [app, default clients/gpui/target/app/Wheel Dev.app]
set -u
ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
PROJ=${1:-$ROOT}
APP=${2:-$ROOT/clients/gpui/target/app/Wheel Dev.app}
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=${WHEELHOUSE_PANES_DIR:-/private/tmp/claude/wheel/wheelhouse-panes-app}
SHOTS=${SHOTS:-$T/shots}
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
mkdir -p "$T/support" "$T/logs" "$T/plugins" "$SHOTS"
: > "$T/machine.toml"
ln -s "$ROOT/plugins/wheelhouse" "$T/plugins/wheelhouse"

env -u WHEEL_SPACE -u WHEEL_PANE "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" >> "$T/wheeld.out" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_SPACE -u WHEEL_PANE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
AUTH="Authorization: Bearer $(cat "$T/support/token")"
dbg() { curl -s -G -H "$AUTH" -X POST "http://127.0.0.1:$DEBUG/plugin" --data-urlencode "pane=$PANE" "$@"; }

SPACE=$(w space new "$PROJ")
PANE=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
w pane kind "$PANE" plugin --plugin wheelhouse --plugin-pane queue > /dev/null

env -u WHEEL_SPACE -u WHEEL_PANE WHEEL_HIDDEN=1 WHEEL_DEBUG_PORT=$DEBUG WHEEL_URL="ws://127.0.0.1:$PORT/ws" \
  WHEEL_TOKEN_FILE="$T/support/token" WHEEL_CLIENT_SPACE="$SPACE" \
  "$APP/Contents/MacOS/wheel-gpui" --space "$SPACE" > "$T/app.out" 2>&1 &
PIDS+=($!)

PASS=0 FAILS=0
ok() { echo "ok   $*"; PASS=$((PASS + 1)); }
fail() { echo "FAIL $*"; FAILS=$((FAILS + 1)); }

# q <python expression over `cs` (the components) and `d` (the whole state)>: prints its value for the current state.
q() {
  dbg --data-urlencode action=state > "$T/state.json" 2>/dev/null
  python3 - "$T/state.json" "$1" <<'PY' 2>/dev/null
import json, sys
d = json.load(open(sys.argv[1]))
cs = d.get("components", [])
def find(kind, label=None, text=None):
    for i, c in enumerate(cs):
        if c.get("type") != kind: continue
        if label is not None and label not in c.get("label", ""): continue
        if text is not None and not any(x.get("text") == text for x in cs[i + 1:i + 5] if x.get("type") == "Text"): continue
        return c
    return {}
v = eval(sys.argv[2])
print(v if not isinstance(v, bool) else ("yes" if v else "no"))
PY
}

# Waits until the pane's page has drawn: no "Reading …" text, at least `min` components, and `ready` (a q expression).
wait_page() {
  local min=$1 ready=$2
  for _ in $(seq 1 200); do
    [ "$(q "len(cs) >= $min and not any(c.get('text', '').startswith('Reading') for c in cs) and ($ready)")" = yes ] && return 0
    sleep 0.3
  done
  return 1
}

# pane <name> <min components> <ready expr> <event: set|press|none> <component expr> <value> <after expr>
pane() {
  local name=$1 min=$2 ready=$3 kind=$4 comp=$5 value=$6 after=$7
  w pane kind "$PANE" plugin --plugin wheelhouse --plugin-pane "$name" > /dev/null
  if ! wait_page "$min" "$ready"; then
    fail "$name: the page never drew: $(head -c 300 "$T/state.json")"; return
  fi
  ok "$name: draws $(q 'len(cs)') components, $(q "sum(1 for c in cs if c.get('type') == 'TableRow')") table rows"
  [ "$(q "d.get('error') is None")" = yes ] && ok "$name: no script error" || fail "$name: script error $(q "d.get('error')")"
  sleep 1
  local r0 id
  r0=$(q "d['perf']['renders']")
  if [ "$kind" != none ]; then
    id=$(q "($comp).get('id', '')")
    [ -n "$id" ] || { fail "$name: no component for the event"; return; }
    if [ "$kind" = set ]; then
      dbg --data-urlencode action=set --data-urlencode "component=$id" --data-urlencode "value=$value" > /dev/null
    else
      dbg --data-urlencode action=press --data-urlencode "component=$id" > /dev/null
    fi
    sleep 1
    [ "$(q "$after")" = yes ] && ok "$name: the $kind showed its change" || fail "$name: the $kind of $id did not show ($after); state $(q "d['state']"), fields and buttons: $(q "[(c['id'], c.get('label'), c.get('value'), c.get('disabled')) for c in cs if c.get('type') in ('TextField', 'Button')][-6:]")"
  else
    sleep 1
  fi
  [ "$(q "d.get('error') is None")" = yes ] && ok "$name: no script error after the event" || fail "$name: script error after the event: $(q "d.get('error')")"
  local r1
  r1=$(q "d['perf']['renders']")
  [ "$r1" = "$r0" ] && ok "$name: the event ran no view (renders $r0)" || fail "$name: renders went $r0 -> $r1"
  curl -s -X POST -H "$AUTH" "http://127.0.0.1:$DEBUG/window/snapshot?path=$SHOTS/wheelhouse-$name.png" > /dev/null
  [ -s "$SHOTS/wheelhouse-$name.png" ] && ok "$name: snapshot $SHOTS/wheelhouse-$name.png" || fail "$name: no snapshot"
}

pane issues 8 "bool(find('TextField', 'New issue title'))" set "find('TextField', 'New issue title')" "probe title" \
  "find('TextField', 'New issue title').get('value') == 'probe title' and not find('Button', text='Create').get('disabled')"
pane implement 8 "bool(find('TextField', 'Brief'))" set "find('TextField', 'Brief')" "probe brief" \
  "find('TextField', 'Brief').get('value') == 'probe brief' and not find('Button', text='Start agent').get('disabled')"
pane swarm 8 "bool(find('TextField', 'Brief'))" set "find('TextField', 'Brief')" "probe brief" \
  "find('TextField', 'Brief').get('value') == 'probe brief' and not find('Button', text='Start agent').get('disabled')"
pane project 6 "bool(find('Button', text='Edit vision'))" press "find('Button', text='Edit vision')" "" \
  "bool(find('TextField', 'What this project is for')) and bool(find('Button', text='Cancel'))"
pane repo 8 "any(c.get('type') == 'TableRow' for c in cs)" set "find('TextField')" "zzzz-no-branch" \
  "find('TextField').get('value') == 'zzzz-no-branch' and not any(c.get('type') == 'TableRow' for c in cs)"
pane prs 6 "bool(find('TextField'))" set "find('TextField')" "zzzz-no-pr" \
  "find('TextField').get('value') == 'zzzz-no-pr' and not any(c.get('type') == 'TableRow' for c in cs)"
# Diff opens on its first file, so its previous-file button is disabled and the first enabled Button is next-file; after
# the press the second file is open and both steps are enabled. Needs a project with three or more changed files.
pane diff 4 "any(c.get('type') == 'Button' and c.get('disabled') for c in cs)" press \
  "next((c for c in cs if c.get('type') == 'Button' and not c.get('disabled')), {})" "" \
  "any(c.get('type') == 'Button' for c in cs) and not any(c.get('type') == 'Button' and c.get('disabled') for c in cs)"
pane queue 2 "True" none "" "" ""

echo "$PASS passed, $FAILS failed"
exit $((FAILS > 0))
