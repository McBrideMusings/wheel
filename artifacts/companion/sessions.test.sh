#!/bin/bash
# Checks sessions.sh and sessions.js together, with a jq on PATH that fails (macOS 15 and later ship
# /usr/bin/jq, older ones do not): a fixture roots directory (two
# transcripts written now with different cwd, one written 60 s ago, a subagent's) and a fake wheel
# CLI answering status and perm list with a nested layout. Needs node to run sessions.js.
# Run: bash artifacts/companion/sessions.test.sh
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
node="$(command -v node)" || { echo "this check needs node (to run sessions.js)" >&2; exit 2; }
pass=0; failed=0
eq() { if [ "$2" = "$3" ]; then pass=$((pass + 1)); echo "ok   $1"; else failed=$((failed + 1)); echo "FAIL $1: got $2, want $3"; fi; }

mkdir -p "$tmp/roots/a" "$tmp/roots/b" "$tmp/data" "$tmp/nojq"
printf '#!/bin/sh\necho "jq called: $*" >&2\nexit 127\n' >"$tmp/nojq/jq" && chmod +x "$tmp/nojq/jq"
printf '{"type":"summary"}\nnot json\n{"cwd":"/Users/x/Projects/al \\"pha\\"","type":"user"}\n' >"$tmp/roots/a/s-alpha.jsonl"
printf '{"cwd":"/Users/x/Projects/beta","type":"user"}\n' >"$tmp/roots/b/s-beta.jsonl"
printf '{"cwd":"/Users/x/Projects/old","type":"user"}\n' >"$tmp/roots/b/s-old.jsonl"
mkdir -p "$tmp/roots/a/s-alpha/subagents"
printf '{"cwd":"/Users/x/Projects/alpha","type":"user"}\n' >"$tmp/roots/a/s-alpha/subagents/agent-1.jsonl"
touch -t "$(date -v-60S +%Y%m%d%H%M.%S)" "$tmp/roots/b/s-old.jsonl"
printf '{"source":"all","roots":["%s"],"max":8}\n' "$tmp/roots" >"$tmp/config.json"

# A fake wheel: two spaces, agent panes nested in splits; w1 busy, w2 idle but asking, w3 idle.
cat >"$tmp/wheel" <<'SH'
#!/bin/sh
case "$1" in
  status) cat <<'J' ;;
{"spaces":[{"id":"s1","cwd":"/p/one","root":{"node":"split","children":[{"node":"pane","id":"p1","kind":"agent","agent":"w1","state":{"phase":"busy","note":null}},{"node":"split","children":[{"node":"pane","id":"p2","kind":"agent","agent":"w2","state":{"phase":"ready"}},{"node":"pane","id":"p9","kind":"terminal"}]}]}},{"id":"s2","cwd":"/p/two","root":{"node":"pane","id":"p3","kind":"agent","agent":"w3","state":{"phase":"ready"}}}]}
J
  perm) echo '[{"id":"q1","agent":"w2"}]' ;;
  *) exit 1 ;;
esac
SH
chmod +x "$tmp/wheel"

run() { env PATH="$tmp/nojq:/usr/bin:/bin" WHEEL_DATA_DIR="$tmp/data" COMPANION_CONFIG="$tmp/config.json" WHEEL_BIN="${1:-$tmp/wheel}" /bin/bash "$here/sessions.sh"; }
# rows <max> <js expression over {sessions, error}>
rows() { "$node" --input-type=module -e "import { readFileSync } from 'node:fs'; import { sessionsOf } from '$here/sessions.js'; const r = sessionsOf(JSON.parse(readFileSync('$tmp/data/sessions.json', 'utf8')), $1); console.log($2);"; }
ids='JSON.stringify(r.sessions.map((s) => [s.id, s.project, s.state]))'

run
eq "all: lists exactly the two recent transcripts" "$(rows 8 "JSON.stringify(r.sessions.map((s) => [s.id, s.project, s.state]).sort())")" \
  '[["s-alpha","/Users/x/Projects/al \"pha\"","working"],["s-beta","/Users/x/Projects/beta","working"]]'
eq "all: a subagent transcript is not a session" "$(rows 8 'r.sessions.length')" 2
eq "all: no error" "$(rows 8 "r.error || 'none'")" none
eq "max caps the list" "$(rows 1 'r.sessions.length')" 1

printf '{"source":"wheel"}\n' >"$tmp/config.json"
run
eq "wheel: the busy pane works, the asking one waits, the idle one is left out" "$(rows 8 "$ids")" \
  '[["w1","/p/one","working"],["w2","/p/one","waiting"]]'
run /nonexistent
eq "wheel: a missing wheel CLI is reported" "$(rows 8 'r.error')" "wheel status or perm list failed"

printf '{"source":"session:p2","roots":["%s"]}\n' "$tmp/roots" >"$tmp/config.json"
run
eq "session:<pane> lists only that pane" "$(rows 8 "$ids")" '[["w2","/p/one","waiting"]]'

printf '{"source":"session:s-beta","roots":["%s"]}\n' "$tmp/roots" >"$tmp/config.json"
run /nonexistent
eq "session:<id> on a transcript lists only it" "$(rows 8 "r.sessions.map((s) => s.id).join(',')")" s-beta
eq "and the failed pane lookup is not news" "$(rows 8 "r.error || 'none'")" none

printf '{"source":"nonsense"}\n' >"$tmp/config.json"
run
eq "an unknown source is reported" "$(rows 8 'r.error')" "source nonsense is not all, wheel or session:<id>"

printf '{bad' >"$tmp/config.json"
run
eq "an unreadable config.json is reported" "$(rows 8 'r.error')" "config.json is unreadable"

echo "$pass passed, $failed failed"
[ "$failed" = 0 ]
