#!/bin/bash
# Check who-made-and-changed-each-artifact (wheel-gvq9) against a throwaway wheeld running two
# fake agents at once. Each agent pane makes one artifact through `wheel artifact new` run with its
# WHEEL_PANE; then, for ROUNDS rounds, both agents are sent "write file" at the same moment, each
# to an artifact picked at random, so their turns overlap. `wheel artifact show --json` must name
# the right agent for every make and every change. The same run also scores the folder-watch
# alternative: each change given to whichever agent was mid-turn when the file's mtime says it was
# written, read from `wheel agent events --follow`. Prints PASS or FAIL per check and the numbers.
# Uses no GUI, focus, mouse or keyboard. Everything it starts is killed by pid at the end.
#
#   tools/artifact-authorship.sh   # needs cargo build -p wheeld -p wheel-cli --bins
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
ROUNDS=${ROUNDS:-20}
T=/private/tmp/claude/wheel/artifact-authorship
PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
FAILS=0
PIDS=()

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in "${PIDS[@]}"; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT

for f in "$WHEELD" "$WHEEL" "$FAKE"; do
  [ -x "$f" ] || { echo "missing $f: run cargo build -p wheeld -p wheel-cli --bins" >&2; exit 2; }
done

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/proj"
printf '[agent.claude]\ncommand = "%s"\n' "$FAKE" > "$T/machine.toml"
WHEEL_LOG=info,wheeld::authorship=debug SHELL=/bin/sh "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" \
  --machine-file "$T/machine.toml" --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=("$!")
command -v portman > /dev/null && portman keep "$!" "artifact-authorship check" > /dev/null 2>&1
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
w() { env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }
# The CLI as an agent's own Bash call runs it: WHEEL_PANE and WHEEL_SPACE set to its pane's.
as_pane() { local pane=$1; shift; WHEEL_PANE=$pane WHEEL_SPACE=$SPACE "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$T/support/token" "$@"; }

w agent events --follow > "$T/events.jsonl" 2> "$T/events.err" &
PIDS+=("$!")
sleep 1
SPACE=$(w space new --dir "$T/proj")
A=$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')
B=$(w pane split "$A" right)
w pane rename "$A" "Agent A" > /dev/null
w pane rename "$B" "Agent B" > /dev/null
w pane start "$A" agent --agent claude --message hello > /dev/null 2>&1
w pane start "$B" agent --agent claude --message hello > /dev/null 2>&1
sleep 2

DIR_A=$(as_pane "$A" artifact new art-a 2> /dev/null)
DIR_B=$(as_pane "$B" artifact new art-b 2> /dev/null)
[ -d "$DIR_A" ] && [ -d "$DIR_B" ] && pass "both agents made an artifact" || fail "artifact new: '$DIR_A' '$DIR_B'"

# A page registered from one file at the project's top owns that file, not the folder around it.
printf '<p>report</p>\n' > "$T/proj/report.html"
w artifact add "$T/proj/report.html" --space "$SPACE" > /dev/null 2>&1
w agent send "$A" "write file $T/proj/notes.txt" > /dev/null 2>&1
w agent send "$A" "write file $T/proj/report.html" > /dev/null 2>&1
w artifact show report --space "$SPACE" --json > "$T/report.json"
python3 - "$T/report.json" <<'PY2' && pass "a single-file artifact logs a write to its file and none to the folder around it" || fail "single-file artifact: $(cat "$T/report.json")"
import json, sys
files = [e.get("file") for e in json.load(open(sys.argv[1])).get("history", [])]
assert files == ["report.html"], files
PY2
# A name removed and registered again does not inherit the old maker.
w artifact remove report --space "$SPACE" > /dev/null 2>&1
w artifact add "$T/proj/report.html" --space "$SPACE" > /dev/null 2>&1
[ -z "$(w artifact show report --space "$SPACE" --json | python3 -c 'import json,sys; print(json.load(sys.stdin).get("history") or "")')" ] \
  && pass "a removed and re-added artifact starts with no history" || fail "re-added artifact kept its history"

python3 - "$ROUNDS" "$A" "$B" "$DIR_A" "$DIR_B" > "$T/truth.tsv" <<'PYEOF'
import random, sys
rounds, a, b, da, db = int(sys.argv[1]), *sys.argv[2:]
random.seed(7)
for i in range(rounds):
    for pane in (a, b):
        art, d = random.choice([("art-a", da), ("art-b", db)])
        print(f"{i}\t{pane}\t{art}\t{d}/r{i}-{pane}.txt")
PYEOF
for i in $(seq 0 $((ROUNDS - 1))); do
  SENDS=()
  while IFS=$'\t' read -r _ pane _ file; do
    w agent send "$pane" "write file $file" > /dev/null 2>&1 &
    SENDS+=("$!")
  done < <(awk -v i="$i" -F'\t' '$1 == i' "$T/truth.tsv")
  # agent send prints the reply until the turn ends, so both turns are over here.
  wait "${SENDS[@]}"
done
sleep 1
w artifact show art-a --space "$SPACE" --json > "$T/art-a.json"
w artifact show art-b --space "$SPACE" --json > "$T/art-b.json"
w artifact show art-a --space "$SPACE" > "$T/art-a.txt"
w status --json > "$T/status.json"

python3 - "$T" "$A" "$B" <<'PYEOF'
import json, os, sys
t, a, b = sys.argv[1:]
status = json.load(open(f"{t}/status.json"))
def panes(node):
    if node.get("node") == "pane":
        yield node
    else:
        for k in ("a", "b"):
            yield from panes(node[k])
agent_of = {}
for s in status["spaces"]:
    for p in panes(s["root"]):
        if p.get("kind") == "agent":
            agent_of[p["id"]] = p["agent"]
truth = [l.rstrip("\n").split("\t") for l in open(f"{t}/truth.tsv")]
hist = {n: json.load(open(f"{t}/{n}.json")).get("history", []) for n in ("art-a", "art-b")}
made_ok = sum(1 for n, p in (("art-a", a), ("art-b", b)) if hist[n] and hist[n][0]["action"] == "made" and hist[n][0]["pane"] == p and hist[n][0]["agent"] == agent_of[p])
print(f"made: {made_ok}/2 named the right agent")
logged = {(n, e["file"]): e for n in hist for e in hist[n] if e["action"] == "changed"}
ok = sum(1 for _, pane, art, f in truth if (e := logged.get((art, os.path.basename(f)))) and e["pane"] == pane and e["agent"] == agent_of[pane])
print(f"changed (agent event stream): {ok}/{len(truth)} right, {len(logged)} logged")
# Folder watch + whoever is mid-turn: busy windows from turn_start/turn_end, the write time from
# the file's mtime (the moment a watcher would see it, at best).
ev = [json.loads(l) for l in open(f"{t}/events.jsonl") if l.strip()]
windows = {}
open_at = {}
for e in ev:
    if e["event"] == "turn_start":
        open_at[e["agent"]] = e["at_ms"]
    elif e["event"] == "turn_end" and e["agent"] in open_at:
        windows.setdefault(e["agent"], []).append((open_at.pop(e["agent"]), e["at_ms"]))
watch_ok = ambiguous = 0
for _, pane, art, f in truth:
    at = os.stat(f).st_mtime_ns // 1_000_000
    busy = [ag for ag, ws in windows.items() if any(s <= at <= e for s, e in ws)]
    if len(busy) > 1:
        ambiguous += 1
    # With two busy, the guess is the one whose turn started last; with one, that one.
    pick = max(busy, key=lambda ag: max(s for s, e in windows[ag] if s <= at <= e)) if busy else None
    watch_ok += pick == agent_of[pane]
print(f"changed (folder watch + busy agent): {watch_ok}/{len(truth)} right, {ambiguous} with both agents mid-turn")
json.dump({"made": made_ok, "changed": ok, "watch": watch_ok, "ambiguous": ambiguous, "total": len(truth)}, open(f"{t}/score.json", "w"))
PYEOF
python3 - "$T" "$ROUNDS" <<'PYEOF' && pass "the log names the right agent for every make and change" || fail "the log missed or misnamed one: $(cat "$T/score.json")"
import json, sys
s = json.load(open(f"{sys.argv[1]}/score.json"))
assert s["made"] == 2 and s["changed"] == s["total"] == 2 * int(sys.argv[2]), s
PYEOF
grep -q "made .* by w.* in pane $A \"Agent A\"" "$T/art-a.txt" && pass "artifact show prints who made it" || fail "artifact show: $(cat "$T/art-a.txt")"
python3 - "$T/logs" <<'PYEOF'
import glob, re, statistics, sys
us = [int(m.group(1)) for f in glob.glob(f"{sys.argv[1]}/*") for l in open(f, errors="replace") if "artifact change logged" in l for m in [re.search(r"us=(\d+)", l)] if m]
if us:
    us.sort()
    print(f"cost per change: median {statistics.median(us):.0f} us, max {us[-1]} us over {len(us)} changes")
PYEOF
echo "$FAILS failed"
[ "$FAILS" -eq 0 ]
