#!/bin/bash
# detached.sh <log> <command...>: run the command so that ending the process tree that started it
# does not end it, follow its output until it exits, and exit with its status.
#
# A deploy run by an agent has the agent as an ancestor, and the deploy's own compat-level step
# re-executes wheeld, which ends every agent and what runs under it. The command runs as a
# grandchild orphaned to launchd in its own session, writing to <log>, so that step cannot stop the
# host restarts and plugin installs that come after it. The status the command ended with goes to
# <log>.status.
set -u
LOG="${1:?usage: detached.sh <log> <command...>}"
shift
[ $# -gt 0 ] || { echo "usage: detached.sh <log> <command...>" >&2; exit 2; }
STATUS="$LOG.status"
mkdir -p "$(dirname "$LOG")"
rm -f "$STATUS"
touch "$LOG"
tail -n 0 -f "$LOG" &
follower=$!
trap 'kill "$follower" 2>/dev/null' EXIT
perl -MPOSIX -e '
  my ($log, $status) = (shift, shift);
  fork and exit; POSIX::setsid(); fork and exit;
  open STDIN, "<", "/dev/null"; open STDOUT, ">>", $log; open STDERR, ">&STDOUT";
  system(@ARGV); my $code = $? >> 8;
  open F, ">", $status; print F "$code\n"; close F;
  exit $code;' "$LOG" "$STATUS" "$@"
until [ -f "$STATUS" ]; do sleep 1; done
sleep 1
exit "$(cat "$STATUS")"
