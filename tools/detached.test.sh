#!/bin/bash
# Self-check for detached.sh: the command finishes and reports its status after the process tree
# that started it is killed, and a failing command's status comes back.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
DIR="$(mktemp -d /private/tmp/claude/detached-test.XXXXXX 2>/dev/null || mktemp -d)"
trap 'rm -rf "$DIR"' EXIT
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

bash "$HERE/detached.sh" "$DIR/a.log" bash -c 'echo hi; exit 3' >/dev/null
[ $? -eq 3 ] && ok "the command's exit status comes back" || bad "the command's exit status comes back"

bash "$HERE/detached.sh" "$DIR/b.log" bash -c 'sleep 3; echo finished' >/dev/null &
runner=$!
sleep 1
pkill -TERM -P "$runner" 2>/dev/null
kill -KILL "$runner" 2>/dev/null
sleep 4
grep -q finished "$DIR/b.log" && [ "$(cat "$DIR/b.log.status" 2>/dev/null)" = 0 ] \
  && ok "the command finishes after the process that started it is killed" \
  || bad "the command finishes after the process that started it is killed"
[ "$fails" -eq 0 ] && echo "all passed" || exit 1
