#!/bin/bash
# Check the sample guidance docs/guidance/turn-artifact.md (wheel-7bjs.1): a throwaway wheeld whose
# guidance.md is the sample starts a real Claude Code agent in a scratch project, sends it one
# message asking for a small piece of work, and asserts after that one turn that the project has a
# new artifact and a web pane in the agent's space shows it. Costs one real model turn. Uses no
# GUI, focus, mouse or keyboard; everything it starts is killed by pid at the end.
#
#   tools/guidance-turn-artifact.sh     # needs cargo build -p wheeld -p wheel-cli --bins
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=/private/tmp/claude/wheel/guidance-turn-artifact
PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
FAILS=0
PIDS=()

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

cleanup() {
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill "$pid" 2>/dev/null; done
  sleep 0.5
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill -9 "$pid" 2>/dev/null; done
}
trap cleanup EXIT

for f in "$WHEELD" "$WHEEL"; do
  [ -x "$f" ] || { echo "missing $f: run cargo build -p wheeld -p wheel-cli --bins" >&2; exit 2; }
done
command -v claude > /dev/null || { echo "missing claude on PATH" >&2; exit 2; }

rm -rf "$T"
mkdir -p "$T/support" "$T/logs" "$T/bin" "$T/machine" "$T/project"
cp "$ROOT/docs/guidance/turn-artifact.md" "$T/machine/guidance.md"
: > "$T/machine/wheel.toml"
# Something small to work on: the agent reads it and reports what it found.
cat > "$T/project/sizes.txt" <<'EOF'
alpha 120
bravo 45
charlie 300
EOF
git -C "$T/project" init -q

SHELL=/bin/sh "$ROOT/tools/check-wheeld.sh" "$WHEELD" --listen "127.0.0.1:$PORT" --support-dir "$T/support" --machine-file "$T/machine/wheel.toml" \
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

wheel guidance show > "$T/guidance-show.txt" 2>&1
grep -q "Put each turn's result in a pane beside the chat" "$T/guidance-show.txt" \
  && pass "wheel guidance show carries the sample" || fail "guidance show: $(tail -5 "$T/guidance-show.txt")"

# Installed on a machine set up through Settings › Artifacts; a fresh support dir has none.
wheel artifact builtin install markdown > "$T/builtin.txt" 2>&1 || { echo "builtin install failed: $(cat "$T/builtin.txt")" >&2; exit 2; }

space=$(wheel space new --dir "$T/project")
pane=$(wheel pane ls | awk -v s="$space" '$1 == s {print $2; exit}')
wheel pane start "$pane" agent --agent claude --permission-mode bypassPermissions > "$T/start.txt" 2>&1
wheel agent wait "$pane" --timeout 120 > /dev/null
wheel artifact ls --space "$space" --json > "$T/artifacts-before.json" 2>&1

wheel agent send "$pane" "Read sizes.txt and tell me which entry is largest and what the three add up to." \
  --timeout 900 > "$T/send.txt" 2> "$T/send.err"
wheel agent read "$pane" > "$T/transcript.txt" 2>&1
wheel artifact ls --space "$space" --json > "$T/artifacts-after.json" 2>&1
wheel status --json > "$T/status.json" 2>&1

python3 - "$T/artifacts-before.json" "$T/artifacts-after.json" "$T/status.json" "$space" "$pane" > "$T/verdict.txt" <<'PYEOF'
import json, sys
def names(path):
    data = json.load(open(path))
    rows = data if isinstance(data, list) else data.get("artifacts", [])
    return {r["name"]: r.get("renderer") for r in rows if r.get("scope") == "project"}
after = names(sys.argv[2])
new = set(after) - set(names(sys.argv[1]))
status = json.load(open(sys.argv[3]))
space_id, agent_pane = sys.argv[4], sys.argv[5]
shown = []
def walk(node):
    if isinstance(node, dict):
        if node.get("kind") == "web" and node.get("id", node.get("pane")) != agent_pane:
            shown.append(json.dumps(node))
        for v in node.values():
            walk(v)
    elif isinstance(node, list):
        for v in node:
            walk(v)
spaces = [s for s in status.get("spaces", []) if s.get("id") == space_id]
walk(spaces)
hit = [n for n in new if any(f'"{n}"' in s for s in shown)]
print("new artifacts:", sorted(new))
print("web panes:", len(shown))
print("shown:", hit)
print("renderers:", [after[n] for n in hit])
sys.exit(0 if hit else 1)
PYEOF
if [ $? -eq 0 ]; then pass "after one turn a web pane in the agent's space shows a new artifact ($(sed -n 3p "$T/verdict.txt"))"
else fail "no new artifact shown beside the chat: $(tr '\n' ' ' < "$T/verdict.txt"); transcript in $T/transcript.txt"; fi
grep -q "^renderers: \['markdown'" "$T/verdict.txt" \
  && pass "the page is a markdown post, as the sample says" || fail "page is not a markdown post: $(sed -n 4p "$T/verdict.txt")"

echo "transcript: $T/transcript.txt"
[ "$FAILS" -eq 0 ] && echo "ALL PASS" || { echo "$FAILS FAILED"; exit 1; }
