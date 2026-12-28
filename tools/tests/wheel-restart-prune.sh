#!/bin/bash
# wheel-restart deletes old versions after a restart that answered, the one that ran before and the
# `previous` link included, keeping current, staged and any a process runs from; one that did not
# answer rolls back and deletes nothing. Linux only (/proc, flock); scratch HOME, stubbed systemctl.
#   bash tools/tests/wheel-restart-prune.sh [<wheel-restart>]
set -euo pipefail
[ "$(uname)" = Linux ] || { echo "skipped: wheel-restart runs on Linux only"; exit 0; }

SRC="${1:-$(cd "$(dirname "$0")/../.." && pwd)/daemon/linux/wheel-restart}"
T="$(mktemp -d)"
running=
trap '[ -z "$running" ] || kill "$running"; rm -rf "$T"' EXIT
export HOME="$T/home" USER="${USER:-$(id -un)}"
root="$HOME/.local/share/wheel-prune-test/server"
mkdir -p "$root/versions" "$T/bin" "$HOME/.config/systemd/user"
for v in s0-old s1-prev s2-cur s3-run s4-stale; do mkdir "$root/versions/$v"; done
# A version's `wheel`: `status` answers as source $2 with uptime $3 ("" answers nothing).
stub() {
  printf '#!/bin/sh\ncase "$*" in *status*) [ -z "%s" ] || echo %s ;; esac\n' "$2" "'{\"host\":{\"source\":\"$2\"},\"uptime_secs\":$3}'" >"$root/versions/$1/wheel"
  chmod +x "$root/versions/$1/wheel"
}
stub s2-cur s2 100
ln -s versions/s2-cur "$root/current"
ln -s versions/s2-cur "$root/staged"
ln -s versions/s1-prev "$root/previous"
cp "$(command -v sleep)" "$root/versions/s3-run/wheeld"
"$root/versions/s3-run/wheeld" 60 &
running=$!
printf '#!/bin/sh\ncase "$*" in *MainPID*) echo 1 ;; esac\n' >"$T/bin/systemctl"
printf '#!/bin/sh\necho yes\n' >"$T/bin/loginctl"
# The 30 s wait for an answer takes no time between probes.
printf '#!/bin/sh\n' >"$T/bin/sleep"
chmod +x "$T/bin/systemctl" "$T/bin/loginctl" "$T/bin/sleep"
export PATH="$T/bin:$PATH"
: >"$HOME/.config/systemd/user/wheel-prune-test.service"

fail() { echo "FAIL: $*" >&2; exit 1; }
left() { ls "$root/versions" | tr '\n' ' '; }
restart() { out="$(bash "$SRC" wheel-prune-test 127.0.0.1:1)"; }

restart
grep -qx "how=kept" <<<"$out" || fail "restart report: $out"
grep -qx "pruned=3" <<<"$out" || fail "no pruned=3: $out"
[ "$(left)" = "s2-cur s3-run " ] || fail "left $(left)"
[ ! -L "$root/previous" ] || fail "previous is still there"

# A staged version that never answers is rolled back, and nothing is deleted.
mkdir "$root/versions/s5-bad"
stub s5-bad "" 0
ln -sfn versions/s5-bad "$root/staged"
restart
[[ "$out" == *"rolled back to s2-cur"* ]] || fail "no rollback: $out"
[ "$(readlink "$root/current")" = versions/s2-cur ] || fail "current is $(readlink "$root/current")"
[ "$(left)" = "s2-cur s3-run s5-bad " ] || fail "a failed restart left $(left)"

# One that answers takes the place of the version that ran before, which is deleted.
mkdir "$root/versions/s6-new"
stub s6-new s6 0
ln -sfn versions/s6-new "$root/staged"
restart
grep -qx "how=reexec" <<<"$out" || fail "restart report: $out"
[[ "$out" != *error=* ]] || fail "restart report: $out"
[ "$(left)" = "s3-run s6-new " ] || fail "a restart that answered left $(left)"
[ ! -L "$root/previous" ] || fail "previous is still there"
echo "ok: the version before and old ones deleted once the new one answers; a failed restart rolls back"
