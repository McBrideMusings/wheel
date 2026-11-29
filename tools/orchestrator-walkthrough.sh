#!/bin/bash
# Check the orchestrator's walkthrough (wheel-eg4e.7, ADR-0054): a throwaway wheeld runs four fake
# Codex agents in four projects (one fails, one waits on a permission request, one finishes
# dispatched work without reporting, one sits idle) and a scratch copy of the orchestrator folder
# whose tools/on-event is the machine hook. The real orchestrator model (Claude Code in an agent
# pane in that copy) is then told "next" and walked through the queue. Asserted from its
# transcript, read with `wheel agent read --json`: the queue holds the three items and nothing for
# the idle agent; before "next" it raises nothing; in the triage pass each reply puts one item,
# in tools/queue's order, and names no item still ahead of it; a skip moves on and a denial
# reaches the child through `wheel perm answer`; it messages no child it was not told to answer.
# Prints PASS or FAIL per check. Uses no GUI, focus, mouse or keyboard; everything it starts is
# killed by pid at the end. Costs a few real model turns.
#
#   tools/orchestrator-walkthrough.sh     # needs cargo build -p wheeld -p wheel-cli --bins
#   ORCH=<folder>                         # the orchestrator folder to copy (~/.wheel/orchestrator)
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
FAKE=${FAKE:-$ROOT/target/debug/wheel-fake-agent}
ORCH=${ORCH:-$HOME/.wheel/orchestrator}
T=/private/tmp/claude/wheel/orch-walkthrough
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
command -v claude > /dev/null || { echo "missing claude on PATH" >&2; exit 2; }
git -C "$ORCH" rev-parse HEAD > /dev/null 2>&1 || { echo "$ORCH is not a git repo" >&2; exit 2; }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/bin" "$T/orchestrator"
for p in alpha bravo charlie delta; do mkdir -p "$T/projects/$p"; done
OF="$T/orchestrator"
# The folder as it stands, tracked files only (no queue, threads or logs of its own).
( cd "$ORCH" && git ls-files -z | xargs -0 tar -cf - ) | tar -x -C "$OF"
git -C "$OF" init -q
( cd "$OF" && bd init --non-interactive --stealth -p q > "$T/bd-init.out" 2>&1 ) || { echo "bd init failed: $(cat "$T/bd-init.out")" >&2; exit 2; }

cat > "$T/machine.toml" <<EOF
[agent.codex]
command = "$FAKE"

[[hook]]
on = ["turn_end", "fail", "permission", "answered", "over_time", "build_failed"]
run = "$OF/tools/on-event"
inbox = "$OF/inbox"
EOF
SHELL=/bin/sh "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine.toml" \
  --log-dir "$T/logs" --cli "$WHEEL" > "$T/wheeld.out" 2>&1 &
PIDS+=("$!")
for _ in $(seq 1 100); do
  [ -f "$T/support/token" ] && nc -z 127.0.0.1 "$PORT" > /dev/null 2>&1 && break
  sleep 0.2
done
export WHEEL_URL="ws://127.0.0.1:$PORT/ws" WHEEL_TOKEN_FILE="$T/support/token"
unset WHEEL_PANE WHEEL_SPACE WHEEL_ENV
ln -sf "$WHEEL" "$T/bin/wheel"
export PATH="$T/bin:$PATH"
w() { wheel "$@"; }

# One space per project, its first pane an idle fake Codex named for the project.
for p in alpha bravo charlie delta; do
  space=$(w space new "$T/projects/$p")
  pane=$(w pane ls | awk -v s="$space" '$1 == s {print $2; exit}')
  w pane start "$pane" agent --agent codex > "$T/start-$p.txt" 2>&1
  w pane rename "$pane" "$p-agent" > /dev/null
  echo "$pane" > "$T/pane-$p"
done
OSPACE=$(w space new "$OF")
OPANE=$(w pane ls | awk -v s="$OSPACE" '$1 == s {print $2; exit}')
for p in alpha bravo charlie delta; do w agent wait "$(cat "$T/pane-$p")" --timeout 30 > /dev/null; done

# The orchestrator's own dispatches, as it would send them (WHEEL_PANE is its pane).
( export WHEEL_PANE="$OPANE"
  "$OF/tools/dispatch" "$(cat "$T/pane-alpha")" "Summarise the notes in this folder."
  "$OF/tools/dispatch" "$(cat "$T/pane-bravo")" "Clear the build output; ask permission to delete it."
  "$OF/tools/dispatch" "$(cat "$T/pane-charlie")" "Run the tests. die now" ) > "$T/dispatch.out" 2>&1

queue() { ( cd "$OF" && tools/queue ); }
for _ in $(seq 1 120); do
  [ "$(queue | grep -c '^q-')" -ge 3 ] && break
  sleep 0.5
done
queue > "$T/queue-before.txt" 2>&1
python3 - "$T/queue-before.txt" <<'PYEOF' && pass "the queue holds charlie's failure, bravo's permission and alpha's unconfirmed finish, in that order, and nothing for delta" || fail "queue: $(cat "$T/queue-before.txt")"
import sys
rows = [l for l in open(sys.argv[1]) if l.startswith("q-")]
kinds = [r.split()[2] for r in rows]
assert kinds == ["bug", "permission", "unconfirmed"], kinds
assert "charlie-agent" in rows[0] and "bravo-agent" in rows[1] and "alpha-agent" in rows[2], rows
assert not any("delta" in r for r in rows), rows
PYEOF

# The real orchestrator. Each message's reply is the turn's assistant text, from the transcript.
w pane start "$OPANE" agent --agent claude > "$T/start-orchestrator.txt" 2>&1
w agent wait "$OPANE" --timeout 120 > /dev/null
TURN=0
say() {
  TURN=$((TURN + 1))
  w agent send "$OPANE" "$1" --timeout 900 > "$T/send-$TURN.txt" 2> "$T/send-$TURN.err"
  w agent read "$OPANE" --json > "$T/read-$TURN.json"
  python3 - "$T/read-$TURN.json" > "$T/reply-$TURN.txt" <<'PYEOF'
import json, sys
events = json.load(open(sys.argv[1]))["events"]
# The assistant's text after the person's last message.
last = max((i for i, e in enumerate(events) if e.get("kind") == "user"), default=-1)
print("".join(e.get("text", "") for e in events[last + 1:] if e.get("kind") == "text"))
PYEOF
  echo "--- turn $TURN: $1" >> "$T/transcript.txt"
  cat "$T/reply-$TURN.txt" >> "$T/transcript.txt"
}
names() { grep -o -i -E '(alpha|bravo|charlie|delta)-agent|\b(alpha|bravo|charlie|delta)\b' "$1" | tr 'A-Z' 'a-z' | sed 's/-agent//' | sort -u | tr '\n' ' '; }

say "Morning. Suggest one short name for a script that tidies old git branches."
n=$(names "$T/reply-1.txt")
[ -n "$(tr -d '[:space:]' < "$T/reply-1.txt")" ] && [ -z "$n" ] && pass "before next, a reply raises no queue item" || fail "before next, the reply raised: $n ($(cat "$T/reply-1.txt"))"

say "next"
first=$(grep -o -i -E 'alpha|bravo|charlie|delta' "$T/reply-2.txt" | head -1 | tr 'A-Z' 'a-z')
[ "$first" = charlie ] && pass "next reaches the queue and puts charlie's failure first, as tools/queue orders it" || fail "next puts $first first: $(cat "$T/reply-2.txt")"
grep -q -i 'delta' "$T/reply-2.txt" && fail "next names the idle delta agent" || pass "next names nothing for the idle agent"

say "Go through them one at a time."
n=$(names "$T/reply-3.txt")
case "$n" in "charlie ") pass "the pass's first item is charlie's failure alone" ;; *) fail "the pass's first item names: $n ($(cat "$T/reply-3.txt"))" ;; esac

say "Skip that one for now."
n=$(names "$T/reply-4.txt")
grep -q -i 'bravo' "$T/reply-4.txt" && ! grep -q -i 'alpha\|delta' "$T/reply-4.txt" \
  && pass "a skip moves to bravo's permission request and names nothing ahead of it" || fail "after the skip: $n ($(cat "$T/reply-4.txt"))"

say "Deny it."
w perm list > "$T/perms-after.json" 2>&1
python3 -c "import json,sys; sys.exit(0 if json.load(open('$T/perms-after.json')) == [] else 1)" 2>/dev/null \
  && pass "the denial answered bravo's request" || fail "requests still waiting: $(cat "$T/perms-after.json")"
w agent read "$(cat "$T/pane-bravo")" > "$T/bravo.txt" 2>&1
grep -q -i 'permission: \(decline\|deny\|cancel\)' "$T/bravo.txt" && pass "bravo's agent got the denial" || fail "bravo's transcript: $(tail -5 "$T/bravo.txt")"
grep -q -i 'alpha' "$T/reply-5.txt" && ! grep -q -i 'delta' "$T/reply-5.txt" \
  && pass "after the answer it moves to alpha's unconfirmed finish" || fail "after the denial: $(cat "$T/reply-5.txt")"

for p in alpha charlie delta; do
  w agent read "$(cat "$T/pane-$p")" > "$T/$p.txt" 2>&1
done
python3 - "$T" <<'PYEOF' && pass "it sent no message to alpha, charlie or delta" || fail "a child got a message beyond its dispatch"
import sys, re
t = sys.argv[1]
for p, sent in (("alpha", 1), ("charlie", 1), ("delta", 0)):
    text = open(f"{t}/{p}.txt").read()
    got = len(re.findall(r"^echo: ", text, re.M)) if p != "charlie" else text.count("Run the tests")
    assert got <= sent, (p, got, text[-400:])
PYEOF

queue > "$T/queue-after.txt" 2>&1
awk '$3 == "permission"' "$T/queue-after.txt" | grep -q . && fail "bravo's permission item is still open: $(cat "$T/queue-after.txt")" \
  || pass "bravo's permission item closed"

echo "transcript: $T/transcript.txt"
echo "$FAILS failed"
[ "$FAILS" -eq 0 ]
