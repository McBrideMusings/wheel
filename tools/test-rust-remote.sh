#!/bin/bash
# Runs this checkout's HEAD through `make test-rust` on WHEEL_BUILD_HOST, so a landing compiles no server on the Mac.
# HEAD goes to a repo of its own there (~/.cache/wheel-linux-test, beside the deploy's, so neither waits for the
# other); uncommitted edits do not go along, so it refuses a checkout that has some. The exit status is the tests'.
# An unreachable build machine fails it: untested work must not land.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "${WHEEL_BUILD_HOST:-}" ] && [ -f "$HOME/.claude/.env" ]; then
  WHEEL_BUILD_HOST="$(set -a; . "$HOME/.claude/.env"; printf '%s' "${WHEEL_BUILD_HOST:-}")"
fi
[ -n "${WHEEL_BUILD_HOST:-}" ] || { echo "test-rust-remote: set WHEEL_BUILD_HOST to the Linux build machine's ssh destination" >&2; exit 2; }
[ -z "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ] || { echo "test-rust-remote: commit the changes in $ROOT first; only HEAD is tested" >&2; exit 2; }

SSH=(ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15)
commit="$(git -C "$ROOT" rev-parse HEAD)"
echo "test-rust-remote: ${commit:0:9} on $WHEEL_BUILD_HOST"
"${SSH[@]}" "$WHEEL_BUILD_HOST" "git init -q .cache/wheel-linux-test"
GIT_SSH_COMMAND="${SSH[*]}" git -C "$ROOT" push -q -f "$WHEEL_BUILD_HOST:.cache/wheel-linux-test" "$commit:refs/heads/test"
# One run at a time: two would share the target folder and the ports the tests use.
"${SSH[@]}" "$WHEEL_BUILD_HOST" "bash -l -s $commit" <<'EOF'
set -eo pipefail
cd "$HOME/.cache/wheel-linux-test"
exec 9>.git/test.lock
flock 9
git checkout -q --detach --force "$1"
git clean -fdq
env -u CARGO_TARGET_DIR nice make test-rust </dev/null
EOF
