#!/bin/bash
# linux-server.sh runs a step on every host in WHEEL_LINUX_HOSTS: an unreachable one is reported and
# the next still runs, and a host that answers and then fails fails the whole step. ssh is a
# stand-in, so nothing is built or copied.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

mkdir -p "$T/bin" "$T/home/.claude"
# "down" never answers; "broken" answers `true` and fails everything else.
cat >"$T/bin/ssh" <<'EOF'
#!/bin/bash
case "$*" in
  *" down "* | *" other-down "*) echo "no route to host" >&2; exit 255 ;;
  *" true") exit 0 ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$T/bin/ssh"
echo 'WHEEL_LINUX_HOSTS="down other-down"' >"$T/home/.claude/.env"
run() { env -u WHEEL_LINUX_HOSTS HOME="$T/home" PATH="$T/bin:$PATH" "$@" bash "$ROOT/tools/linux-server.sh" restart 2>&1; }

out="$(run)" || fail "unreachable hosts failed the step: $out"
grep -q "linux down: behind" <<<"$out" && grep -q "linux other-down: behind" <<<"$out" || fail "a host from ~/.claude/.env was skipped: $out"

out="$(run WHEEL_LINUX_HOSTS="broken down")" && fail "a host that failed its step passed: $out"
grep -q "linux down: behind" <<<"$out" || fail "the host after a failed one was skipped: $out"

out="$(run WHEEL_LINUX_HOSTS=)" || fail "no host failed the step: $out"
grep -q "no host set" <<<"$out" || fail "no host: $out"
echo "ok: linux-server runs each step on every host"
