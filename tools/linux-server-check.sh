#!/bin/bash
# Drives tools/linux-server.sh against the first Linux host (WHEEL_LINUX_HOSTS, from ~/.claude/.env) with
# a throwaway instance, wheel-check on 127.0.0.1:7491, beside whatever the host runs, and removes
# it afterwards:
#   1. deploy stages a version and leaves the running pid alone
#   2. restart changes the pid and `wheel status` reports the staged source hash
#   3. a second deploy of the same build keeps one version and clears a stale staging folder, and
#      its restart only moves `current`, keeping the pid, since wheeld and the unit are unchanged
#   4. with ssh refused, deploy and restart exit 0 and print the host as behind
#   5. a restart of a running wheeld re-executes it in place (forced with WHEEL_LINUX_REEXEC=1, since
#      the build is unchanged): the pid stays and a shell opened before it answers after it
#   6. a staged version whose wheeld cannot start is rolled back: restart fails, `current` names the
#      version that ran before, and that version answers `wheel status`
#   bash tools/linux-server-check.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
S="$ROOT/tools/linux-server.sh"
[ -f "$HOME/.claude/.env" ] && { set -a; . "$HOME/.claude/.env"; set +a; }
read -r HOST _ <<<"${WHEEL_LINUX_HOSTS:?set WHEEL_LINUX_HOSTS}"
export WHEEL_LINUX_HOSTS="$HOST"
export WHEEL_LINUX_INSTANCE=wheel-check WHEEL_LINUX_LISTEN=127.0.0.1:7491
export WHEEL_LINUX_ARGS="--machine-file %h/.local/share/wheel-check/wheel.toml"
on_host() { ssh -o BatchMode=yes "$HOST" "$@"; }
cleanup() {
  on_host 'systemctl --user disable --now wheel-check.service 2>/dev/null; rm -f ~/.config/systemd/user/wheel-check.service; systemctl --user daemon-reload; rm -rf ~/.local/share/wheel-check ~/.local/state/wheel-check' || true
}
trap cleanup EXIT
cleanup
fail() { echo "FAIL: $*" >&2; exit 1; }
pid() { on_host systemctl --user show -p MainPID --value wheel-check.service; }
cli() { on_host '~/.local/share/wheel-check/server/current/wheel --url ws://127.0.0.1:7491/ws --token-file ~/.local/share/wheel-check/token' "$@"; }

out="$(bash "$S" deploy)"; echo "$out"
hash="$(on_host 'basename "$(readlink ~/.local/share/wheel-check/server/staged)"')"
[ -n "$hash" ] || fail "1: deploy staged nothing"
grep -q "staged $hash; running none" <<<"$out" || fail "1: deploy report"
[ "$(pid)" = 0 ] || fail "1: deploy started wheeld"
echo "ok 1: staged $hash, nothing running"

out="$(bash "$S" restart)"; echo "$out"
first="$(pid)"
[ "$first" != 0 ] || fail "2: no wheeld after the restart"
grep -q "pid 0 -> $first, version $hash, status reports source ${hash%%-*}" <<<"$out" || fail "2: restart report"
echo "ok 2: pid $first, status reports ${hash%%-*}"

on_host 'mkdir ~/.local/share/wheel-check/server/versions/.staging.stale'
out="$(bash "$S" deploy)"; echo "$out"
grep -q "staged $hash, which is running (pid $first)" <<<"$out" || fail "3: second deploy report"
[ "$(pid)" = "$first" ] || fail "3: deploy changed the pid"
[ "$(on_host 'ls -A ~/.local/share/wheel-check/server/versions | wc -l')" = 1 ] || fail "3: more than one version, or a staging folder left"
out="$(bash "$S" restart)"; echo "$out"
[ "$(pid)" = "$first" ] || fail "3: restart changed the pid of an unchanged wheeld"
grep -q "pid $first kept" <<<"$out" || fail "3: restart report"
echo "ok 3: one version, pid $first kept"

term="$(cli term open)"
cli term send "$term" "'export MARK=survived-\$\$'" --enter
out="$(WHEEL_LINUX_REEXEC=1 bash "$S" restart)"; echo "$out"
grep -q "re-executed wheel-check.service in place: pid $first -> $first, version $hash" <<<"$out" || fail "5: restart report"
[ "$(pid)" = "$first" ] || fail "5: the re-exec changed the pid"
cli term send "$term" "'echo got-\$MARK'" --enter
cli term read "$term" --until got-survived- --timeout 10 >/dev/null || fail "5: the shell opened before the re-exec did not answer after it"
echo "ok 5: re-executed in place, pid $first kept, terminal $term still answers"

broken="0000000000000000-broken"
on_host "cp -a ~/.local/share/wheel-check/server/versions/$hash ~/.local/share/wheel-check/server/versions/$broken && printf '#!/bin/sh\nexit 1\n' >~/.local/share/wheel-check/server/versions/$broken/wheeld && ln -sfn ~/.local/share/wheel-check/server/versions/$broken ~/.local/share/wheel-check/server/staged"
if out="$(bash "$S" restart 2>&1)"; then echo "$out"; fail "6: a wheeld that cannot start was reported as a success"; fi
echo "$out"
grep -q "rolled back to $hash" <<<"$out" || fail "6: restart did not say it rolled back"
[ "$(on_host 'basename "$(readlink ~/.local/share/wheel-check/server/current)"')" = "$hash" ] || fail "6: current does not name $hash"
[ "$(on_host 'basename "$(readlink ~/.local/share/wheel-check/server/staged)"')" = "$hash" ] || fail "6: staged still names the broken version"
[ "$(cli status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["host"]["source"])')" = "${hash%%-*}" ] || fail "6: the rolled-back wheeld does not answer as ${hash%%-*}"
echo "ok 6: the broken version rolled back to $hash, which answers"

for step in deploy restart; do
  out="$(WHEEL_LINUX_HOSTS=ssh://nobody@127.0.0.1:1 bash "$S" "$step")" || fail "4: $step exited $?"
  echo "$out"
  grep -q "behind: unreachable" <<<"$out" || fail "4: $step did not say behind"
done
echo "ok 4: refused ssh exits 0 and prints behind"
