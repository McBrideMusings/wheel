#!/usr/bin/env bash
# The streams built-in (ADR-0030, wheel-tqxw.4): its page is pushed the space's [streams] groups
# and each started group's latest lines with no page reload; Start and Stop run exactly as the
# page's own script sends them, in the web pane's space; a group added to wheel.toml reaches the
# page within 2 s; a stopped group keeps its lines and file; a source with a problem is listed
# with it.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj" "$SCR/other"
cat >"$SCR/proj/wheel.toml" <<'EOF'
[streams.pair]
a = "while :; do echo from-a; sleep 0.3; done"
b = "while :; do echo from-b; sleep 0.3; done"

[streams.broken]
bad = { tz = "Nowhere/Never", command = "true" }
EOF
w space new --dir "$SCR/proj" >/dev/null
S="$(w space ls | jget spaces.0.id)"
P="$(w space ls | jget spaces.0.root.id)"
B="$(BASE)/artifacts/$P"
http() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
page_run() { curl -s -b "$SCR/jar" -H 'content-type: application/json' -d "$1" "$B/.wheel/run"; }
# The latest value pushed to the page, as the page's event stream hands it over first.
pushed() { curl -s -b "$SCR/jar" --max-time 1 "$B/.wheel/events" | sed -n 's/^data: //p' | tail -1; }
# A field of the pushed value, by a Python expression over `v`.
field() { pushed | python3 -c "import json,sys; v=json.load(sys.stdin); print($1)" 2>/dev/null; }

expect_out '^streams  shipped ([0-9]+)  installed \1$' "the streams built-in installs" w artifact builtin install streams
expect_exit 0 "a web pane opens it" w pane kind "$P" web --artifact streams --scope machine
eq "and serves its page: 200" "$(http -L -c "$SCR/jar" "$B/index.html?token=$(TOKEN)")" "200"
has_log "streams feed watching pane=$P" "the streams pane watches the wheel.toml files"

has_groups() { [ "$(field "' '.join(g['group'] for g in v['groups'])")" = "$1" ]; }
check "the page is pushed both groups before anything starts" poll 5 has_groups "broken pair"
eq "the broken group's source carries its problem" "$(field "v['groups'][0]['sources'][0].get('problem','')[:2]")" "tz"
eq "and nothing has run yet" "$(field "len(v['runs'])")" "0"

# Another space becomes the active one, so a start that ignored the pane's space would land there.
w space new --dir "$SCR/other" >/dev/null
START="$(page_run '{"command":"wheel stream start \"$GROUP\"","cwd":"/","env":{"GROUP":"pair"}}')"
eq "the page's start command exits 0" "$(printf %s "$START" | jget exit)" "0"
check "it printed the output file" sh -c "printf %s '$START' | grep -q 'wheel-streams'"
running() { [ "$(field "v['groups'][1]['running']")" = "True" ]; }
check "the page is pushed pair running" poll 5 running
eq "in the pane's space $S" "$(w status --json | jget streams.0.space)" "$S"

# The acceptance: the line count grows while the page is not reloaded for 5 s.
RELOADS0="$(grep -c "pane reload pane=$P" "$(LOG)")"
lines() { field "v['runs']['pair']['lines']"; }
N1="$(lines)"
sleep 5
N2="$(lines)"
check "the pushed line count grew over 5 s ($N1 to $N2)" test "${N2:-0}" -gt "${N1:-0}"
RELOADS1="$(grep -c "pane reload pane=$P" "$(LOG)")"
eq "and the pane did not reload" "$RELOADS1" "$RELOADS0"
both() { field "' '.join(sorted({l.split('] ')[0].split('[')[-1] for l in v['runs']['pair']['tail']}))"; }
eq "the pushed tail holds lines of both sources" "$(both)" "a b"
eq "and the run's output file" "$(field "v['runs']['pair']['file']")" "$(w status --json | jget streams.0.file)"

# A group added to the project's wheel.toml reaches the page within 2 s.
printf '\n[streams.added]\nx = "echo added"\n' >>"$SCR/proj/wheel.toml"
check "a group added to wheel.toml is pushed within 2 s" poll 2 has_groups "added broken pair"

STOP="$(page_run '{"command":"wheel stream stop \"$GROUP\"","cwd":"/","env":{"GROUP":"pair"}}')"
eq "the page's stop command exits 0" "$(printf %s "$STOP" | jget exit)" "0"
stopped() { [ "$(field "v['runs']['pair']['running']")" = "False" ]; }
check "the page is pushed pair stopped" poll 5 stopped
check "and its lines stay" test "$(field "len(v['runs']['pair']['tail'])")" -gt 0

BAD="$(page_run '{"command":"wheel stream start \"$GROUP\"","cwd":"/","env":{"GROUP":"broken"}}')"
check "starting the broken group fails" sh -c "test \"\$(printf %s '$BAD' | jget exit)\" != 0"
check "and says why, for the page's error line" sh -c "printf %s '$BAD' | grep -q 'has problems'"

LIST="$(page_run '{"command":"wheel stream ls --json","cwd":"/"}')"
check "the page's Reload lists the pane's space" sh -c "printf %s '$LIST' | grep -q 'added'"

expect_out '^streams  shipped [0-9]+  not installed$' "streams removes" w artifact builtin remove streams
finish
