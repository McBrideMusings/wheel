#!/bin/bash
# test-rust-remote.sh tests HEAD on the build machine and ends with the tests' status; it refuses uncommitted edits,
# a missing setting and an unreachable machine. ssh is a stand-in that runs the remote side here, under a scratch HOME.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

mkdir -p "$T/bin" "$T/home" "$T/box" "$T/repo/tools"
cat >"$T/bin/ssh" <<'EOF'
#!/bin/bash
while [ "${1#-}" != "$1" ]; do shift 2; done
[ "$1" = box ] || exit 255
shift
cd "$BOX" && HOME="$BOX" exec bash -c "$*"
EOF
printf '#!/bin/bash\nexit 0\n' >"$T/bin/flock"
chmod +x "$T/bin/ssh" "$T/bin/flock"
cp "$ROOT/tools/test-rust-remote.sh" "$T/repo/tools/"
g() { git -C "$T/repo" -c user.email=t@t -c user.name=t "$@"; }
suite() { printf 'test-rust:\n\t@echo ran %s; exit %s\n' "$1" "$2" >"$T/repo/Makefile"; }
git init -q "$T/repo"
suite one 0; g add -A; g commit -qm one
run() { env -u WHEEL_BUILD_HOST BOX="$T/box" HOME="$T/home" GIT_SSH_VARIANT=ssh PATH="$T/bin:$PATH" "$@" bash "$T/repo/tools/test-rust-remote.sh" 2>&1; }

out="$(run WHEEL_BUILD_HOST=box)" || fail "passing tests failed: $out"
grep -q "ran one" <<<"$out" || fail "the tests did not run: $out"
suite two 1
out="$(run WHEEL_BUILD_HOST=box)" && fail "uncommitted edits were accepted: $out"
grep -q "commit the changes" <<<"$out" || fail "uncommitted edits: $out"
g commit -qam two
out="$(run WHEEL_BUILD_HOST=box)" && fail "failing tests passed: $out"
grep -q "ran two" <<<"$out" || fail "the new HEAD was not tested: $out"
run WHEEL_BUILD_HOST=down >/dev/null && fail "an unreachable machine passed"
run >/dev/null && fail "no build machine passed"
echo "ok: test-rust-remote tests HEAD on the build machine"
