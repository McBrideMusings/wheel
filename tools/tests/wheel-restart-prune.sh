#!/bin/bash
# wheel-restart deletes old versions after a restart that answered, keeping current, previous,
# staged and any a process runs from. Linux only (/proc, flock); scratch HOME, stubbed systemctl.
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
# `wheel status` of the current version, whose source (s2) the stubbed wheeld answers with.
printf '#!/bin/sh\necho %s\n' "'{\"host\":{\"source\":\"s2\"},\"uptime_secs\":1}'" >"$root/versions/s2-cur/wheel"
chmod +x "$root/versions/s2-cur/wheel"
ln -s versions/s2-cur "$root/current"
ln -s versions/s2-cur "$root/staged"
ln -s versions/s1-prev "$root/previous"
cp "$(command -v sleep)" "$root/versions/s3-run/wheeld"
"$root/versions/s3-run/wheeld" 60 &
running=$!
printf '#!/bin/sh\ncase "$*" in *MainPID*) echo 1 ;; esac\n' >"$T/bin/systemctl"
printf '#!/bin/sh\necho yes\n' >"$T/bin/loginctl"
chmod +x "$T/bin/systemctl" "$T/bin/loginctl"
export PATH="$T/bin:$PATH"
: >"$HOME/.config/systemd/user/wheel-prune-test.service"

fail() { echo "FAIL: $*" >&2; exit 1; }
out="$(bash "$SRC" wheel-prune-test 127.0.0.1:1)"
grep -qx "how=kept" <<<"$out" || fail "restart report: $out"
grep -qx "pruned=2" <<<"$out" || fail "no pruned=2: $out"
left="$(ls "$root/versions" | tr '\n' ' ')"
[ "$left" = "s1-prev s2-cur s3-run " ] || fail "left $left"
echo "ok: old versions deleted; current, previous and a running one kept"
