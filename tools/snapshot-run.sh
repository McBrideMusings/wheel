#!/bin/bash
# Run a deploy from a snapshot of this checkout taken when it starts, so a commit another session
# lands mid-build never mixes two trees into one bundle.
#   snapshot-run.sh <name> <command...>
# The snapshot is the working tree as it is now (HEAD plus tracked edits and untracked files that
# are not ignored), written as a commit through a temporary index so the checkout's own index is
# untouched. It is checked out in a kept worktree, ~/.worktrees/<repo>/deploy-<name>
# ($WHEEL_SNAPSHOT_ROOT/deploy-<name> when set), whose target directories stay warm across deploys,
# and <command> runs there. A lock beside it refuses a second run of the same name while one runs;
# such a refusal exits 75.
set -euo pipefail

NAME="${1:?usage: snapshot-run.sh <name> <command...>}"
shift
[ $# -gt 0 ] || { echo "usage: snapshot-run.sh <name> <command...>" >&2; exit 2; }
# The deploy this runs can stop the app whose pane started it; the lock must outlive the hangup.
trap '' HUP PIPE

HERE="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
MAIN="$(cd "$(git -C "$HERE" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)"
ROOT_DIR="${WHEEL_SNAPSHOT_ROOT:-$HOME/.worktrees/$(basename "$MAIN")}"
mkdir -p "$ROOT_DIR"
# The physical path, as `git worktree list` prints it (/var is /private/var on macOS).
ROOT_DIR="$(cd "$ROOT_DIR" && pwd -P)"
SNAP="$ROOT_DIR/deploy-$NAME"
LOCK="$SNAP.lock"

# The rest runs holding an flock on $LOCK (lockf(1)): the kernel drops it when the run exits,
# however it exits, so no lock outlives its run.
if [ "${SNAPSHOT_RUN_LOCKED:-}" != "$LOCK" ]; then
  set +e
  SNAPSHOT_RUN_LOCKED="$LOCK" lockf -s -t 0 "$LOCK" bash "$0" "$NAME" "$@"
  rc=$?
  set -e
  [ "$rc" = 75 ] && echo "another deploy-$NAME runs (it holds $LOCK); wait for it to finish" >&2
  exit "$rc"
fi
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/snapshot-index.XXXXXX")"
INDEX="$SCRATCH/index"
trap 'rm -rf "$SCRATCH"' EXIT
GIT_INDEX_FILE="$INDEX" git -C "$HERE" read-tree HEAD
GIT_INDEX_FILE="$INDEX" git -C "$HERE" add -A
TREE="$(GIT_INDEX_FILE="$INDEX" git -C "$HERE" write-tree)"
HEAD="$(git -C "$HERE" rev-parse HEAD)"
if [ "$TREE" = "$(git -C "$HERE" rev-parse 'HEAD^{tree}')" ]; then
  COMMIT="$HEAD"
else
  COMMIT="$(git -C "$HERE" commit-tree "$TREE" -p "$HEAD" -m "deploy-$NAME snapshot of $HERE")"
fi

locked() { git -C "$HERE" worktree list --porcelain | awk -v p="worktree $SNAP" '$0 == p { f = 1; next } /^worktree / { f = 0 } f && /^locked/ { found = 1 } END { exit !found }'; }
if [ ! -e "$SNAP/.git" ]; then
  rm -rf "$SNAP"
  # A kept worktree deleted by hand is still registered, and locked; unlock and prune let `add` make it again.
  if locked; then git -C "$HERE" worktree unlock "$SNAP"; fi
  git -C "$HERE" worktree prune
  git -C "$HERE" worktree add -q --detach "$SNAP" "$COMMIT"
else
  git -C "$SNAP" checkout -q --detach --force "$COMMIT"
  # Ignored files (the target directories) stay; anything else left by an earlier run goes.
  git -C "$SNAP" clean -fdq
fi
# The lock keeps worktree cleanup from removing the kept worktree, and its warm target directories,
# once its detached commit is merged.
if ! locked; then git -C "$HERE" worktree lock --reason "deploy-$NAME build cache (tools/snapshot-run.sh)" "$SNAP"; fi
state="clean"
[ "$COMMIT" = "$HEAD" ] || state="HEAD $HEAD with the checkout's uncommitted changes"
echo "deploy-$NAME: building $COMMIT ($state) in $SNAP"
(cd "$SNAP" && env -u SNAPSHOT_RUN_LOCKED "$@")
