#!/usr/bin/env bash
# § 2b-reexec A restart that keeps the terminals (ADR-0063): `wheel restart` re-executes wheeld in
# place, and every terminal keeps its id, shell, job and screen. Also: a handoff of another version
# falls back to reopening the shells, a stale handoff is removed, and kill -9 keeps today's restore.
# An agent's messages the harness had not saved are sent again after the restart.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

STATE="$SCR/spaces.json"
PROJ="$SCR/proj"
mkdir -p "$PROJ"
start_daemon --state-file "$STATE"
WPID="$DPID"

status() { w status; }
carried() { status | jget host.terms_carried; }
term_pid() { status | plutil -convert json -o - - | python3 -c "import json,sys; d=json.load(sys.stdin); print(next((str(t['pid']) for t in d['terms'] if t['id']=='$1'), ''))"; }
term_alive() { status | plutil -convert json -o - - | python3 -c "import json,sys; d=json.load(sys.stdin); print(next((str(t['alive']).lower() for t in d['terms'] if t['id']=='$1'), ''))"; }
# restart_in_place <carried count>: ask for the re-exec and wait for the new wheeld to answer with it.
restart_in_place() {
  w restart >/dev/null 2>&1 || { fail "wheel restart exits 0"; return 1; }
  poll 20 carrying "$1"
}
carrying() { [ "$(carried 2>/dev/null)" = "$1" ]; }

# Zero terminals: the re-exec still comes back, same process.
expect_exit 0 "wheel restart with no terminals exits 0" w restart
check "...wheeld answers again" poll 20 w status
eq "...as the same process" "$(status | jget host.pid)" "$WPID"
check "...the process never exited" kill -0 "$WPID"
eq "...carrying no terminal" "$(carried)" "0"
has_log "re-exec requested"

# Two spaces, a terminal pane in each, plus one in a split: a shell, a job, vim, an exited shell.
S1="$(w space new --dir "$PROJ")"
S2="$(w space new --dir "$SCR")"
P1="$(w space ls | jget spaces.0.root.id)"
P2="$(w space ls | jget spaces.1.root.id)"
w pane kind "$P1" terminal >/dev/null
w pane kind "$P2" terminal >/dev/null
P3="$(w pane split "$P1" right)"
w pane kind "$P3" terminal >/dev/null
P4="$(w pane split "$P2" down)"
w pane kind "$P4" terminal >/dev/null
T1="$(w space ls | jget spaces.0.root.a.term)"
T3="$(w space ls | jget spaces.0.root.b.term)"
T2="$(w space ls | jget spaces.1.root.a.term)"
T4="$(w space ls | jget spaces.1.root.b.term)"
TC="$(w term open --cwd "$SCR")"
check "four pane terminals and one client terminal" test -n "$T1" -a -n "$T2" -a -n "$T3" -a -n "$T4" -a -n "$TC"

w term send "$T1" 'echo marker-$((40+2)); sleep 600' --enter >/dev/null
w term send "$T2" "printf 'one\ntwo\n' > note.txt; vim -u NONE -n note.txt" --enter >/dev/null
w term send "$T4" 'exit 7' --enter >/dev/null
w term send "$TC" 'echo client-$((6*7))' --enter >/dev/null
w term read "$T1" --until marker-42 --timeout 10 >/dev/null
w term read "$TC" --until client-42 --timeout 10 >/dev/null
poll 10 test "$(term_alive "$T4")" = false
SH1="$(term_pid "$T1")"
poll 10 pgrep -P "$SH1" -x sleep
JOB="$(pgrep -P "$SH1" -x sleep | head -1)"
check "the job (sleep 600) runs under T1's shell" test -n "$JOB"
poll 10 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' term read '$T2' --timeout 0.3 | grep -q 'one'"
SH2="$(term_pid "$T2")"; SH3="$(term_pid "$T3")"; SHC="$(term_pid "$TC")"

# Mid-output: T3 prints 3000 numbered lines, pausing every 100, and the restart lands among them.
w term send "$T3" 'i=0; while [ $i -lt 3000 ]; do echo n-$i; i=$((i+1)); [ $((i%100)) = 0 ] && sleep 0.05; done; echo end-$((40+2))' --enter >/dev/null
w term read "$T3" --until n-300 --timeout 10 >/dev/null
# An attached reader loses its connection to the restart (exit 7).
bg sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' term read '$T1' --timeout 30 >/dev/null 2>&1"
READER="$BGPID"
sleep 0.3

check "re-exec with five terminals comes back carrying five" restart_in_place 5
eq "...as the same wheeld process" "$(status | jget host.pid)" "$WPID"
wait "$READER" 2>/dev/null; READ_EXIT=$?
eq "...the attached term read lost its connection (exit 7)" "$READ_EXIT" "7"
eq "T1 keeps its shell" "$(term_pid "$T1")" "$SH1"
eq "T2 (vim) keeps its shell" "$(term_pid "$T2")" "$SH2"
eq "T3 (mid-output) keeps its shell" "$(term_pid "$T3")" "$SH3"
eq "the client terminal keeps its shell" "$(term_pid "$TC")" "$SHC"
eq "the space's panes keep their term ids" "$(w space ls | jget spaces.0.root.a.term) $(w space ls | jget spaces.0.root.b.term) $(w space ls | jget spaces.1.root.a.term)" "$T1 $T3 $T2"
check "the job is still running, same pid" kill -0 "$JOB"
eq "T1 is alive" "$(term_alive "$T1")" "true"
eq "the exited shell stays exited" "$(term_alive "$T4")" "false"
expect_exit 4 "...and a read reports its exit" w term read "$T4" --until never-here --timeout 3
expect_out "marker-42" "a new attach replays the marker printed before" w term read "$T1" --timeout 0.3
REPLAY="$SCR/vim-replay"
w term read "$T2" --timeout 0.3 >"$REPLAY"
check "vim's replay has the shell screen then the alternate screen" perl -0ne 'exit !(/vim -u NONE.*\e\[\?1049h.*one.*two/s)' "$REPLAY"
expect_out "client-42" "the client terminal replays its output" w term read "$TC" --timeout 0.3
w term read "$T3" --until end-42 --timeout 20 >/dev/null
NUMS="$(w term read "$T3" --timeout 0.3 | perl -ne 'print "$1\n" if /^n-(\d+)\s*$/' | tr -d '\r')"
eq "every line printed across the restart is there once, in order" "$(echo "$NUMS" | awk 'NR-1 != $1 { bad=1 } END { print (bad || NR != 3000) ? "gap at " NR : "0..2999" }')" "0..2999"
w term send "$T1" '' --key ctrl-c >/dev/null
w term send "$T1" 'echo after-$((6*7))' --enter >/dev/null
expect_exit 0 "T1's shell takes input after the restart" w term read "$T1" --until after-42 --timeout 10
check "the handoff file is gone" test ! -e "$INST/handoff.json"
has_log "terminal frozen"
has_log "children ended before the re-exec"
has_log "handoff read"
has_log "terminal adopted"
has_log "kept running as $T1"

# A handoff of another version: no terminal is taken over, each pane's shell reopens.
stop_daemon
OLD_T1="$(plutil -extract spaces.0.root.a.term raw -o - "$STATE" 2>/dev/null)"
printf '{"version":999,"held":[],"terms":[]}' >"$SCR/handoff-999.json"
WHEEL_HANDOFF="$SCR/handoff-999.json" start_daemon "${DARGS[@]}"
check "wheeld starts with a handoff of another version" poll 10 w status
has_log "handoff unusable"
eq "...and carries nothing" "$(carried)" "0"
NEW_T1="$(w space ls | jget spaces.0.root.a.term)"
check "...the pane's shell is reopened under a new term id" test -n "$NEW_T1" -a "$NEW_T1" != "$OLD_T1"
eq "...alive" "$(term_alive "$NEW_T1")" "true"
ptmx_held() { echo "$(status | plutil -convert json -o - - | python3 -c "import json,sys; print(len(json.load(sys.stdin)['terms']))") terms, $(lsof -p "$DPID" 2>/dev/null | grep -c ptmx) ptmx fds"; }
BASELINE="$(ptmx_held)"

# A handoff that does not parse names nothing, so wheeld hangs up the PTY master the exec left on
# fd 5 and reaps the child it inherited. The wrapper stands in for the old wheeld's exec.
stop_daemon
printf 'not json' >"$SCR/handoff-bad.json"
REAL_WHEELD="$WHEELD"
WHEELD="$SCR/exec-with-pty.sh"
cat >"$WHEELD" <<EOF
#!/bin/bash
exec 5<>/dev/ptmx
sleep 600 5>&- &
echo \$! >"$SCR/inherited-child"
exec "$REAL_WHEELD" "\$@"
EOF
chmod +x "$WHEELD"
WHEEL_HANDOFF="$SCR/handoff-bad.json" start_daemon "${DARGS[@]}"
WHEELD="$REAL_WHEELD"
check "wheeld starts with a handoff that does not parse" poll 10 w status
has_log "the handoff file is not a handoff"
has_log "shells=1 children=1 .*hung up|hung up.*shells=1 children=1" "...and hangs up the one inherited PTY and child"
eq "...wheeld holds no PTY beyond the same layout's with nothing inherited" "$(ptmx_held)" "$BASELINE"
kill "$(cat "$SCR/inherited-child")" 2>/dev/null

# kill -9: the restore reopens the shells, as before; a handoff left behind is removed unread.
echo '{}' >"$INST/handoff.json"
kill -9 "$DPID"; wait "$DPID" 2>/dev/null; DPID=""
start_daemon "${DARGS[@]}"
check "after kill -9 wheeld starts" poll 10 w status
check "...the stale handoff was removed" test ! -e "$INST/handoff.json"
has_log "removed a handoff file no re-exec handed this wheeld"
NEWER_T1="$(w space ls | jget spaces.0.root.a.term)"
check "...the pane's shell reopened under a new term id" test -n "$NEWER_T1" -a "$NEWER_T1" != "$NEW_T1"

# An agent mid-turn with a message queued, whose harness saved nothing: both are sent again.
w config set --machine agent.claude.command "$FAKE_AGENT" >/dev/null
w config set --machine agent.claude.home "$SCR/claude-home" >/dev/null
AS="$(w space new --dir "$PROJ")"
AP="$(w space ls --json | plutil -convert json -o - - | python3 -c "import json,sys; print(next(s['panes'][0] for s in json.load(sys.stdin) if s['id']=='$AS'))")"
w pane start "$AP" agent --agent claude >/dev/null
w agent wait "$AP" --timeout 10 >/dev/null
bg w agent send "$AP" "permission please"
poll 10 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' agent read '$AP' | grep -q 'rm -rf build'"
bg w agent send "$AP" "and after that"
poll 10 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' agent read '$AP' | grep -q 'and after that'"
rm -rf "$SCR/claude-home/projects"
w restart >/dev/null 2>&1 || fail "wheel restart exits 0"
check "the agent is sent its unsaved messages again" poll 20 grep -Eq "unfinished messages taken over.*resumed.*false.*resent.*2" "$(LOG)"
expect_out "permission please" "...the first one is back in the chat" w agent read "$AP"
w agent read "$AP" | grep -q "wheeld restarted at" && fail "...and no turn-ended message" || ok "...and no turn-ended message"

finish
