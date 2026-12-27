#!/bin/bash
# `snapshot-run.sh` runs a command in a snapshot of the checkout taken when it starts: tracked edits
# and untracked files come along, a commit landed mid-run does not, the checkout's index is left
# alone, and a second run of the same name is refused while one runs. Uses a scratch repo.
#   bash tools/tests/snapshot-run.sh
set -euo pipefail

SRC="$(cd "$(dirname "$0")/../.." && pwd)/tools/snapshot-run.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export WHEEL_SNAPSHOT_ROOT="$T/worktrees"
R="$T/repo"
mkdir -p "$R/tools"
cp "$SRC" "$R/tools/snapshot-run.sh"
printf 'one\n' > "$R/file"
printf 'target/\n' > "$R/.gitignore"
git -C "$R" init -q
git -C "$R" add -A
git -C "$R" -c user.name=t -c user.email=t@t commit -qm one
fail() { echo "FAIL: $*" >&2; exit 1; }

# The run sees a tracked edit and an untracked file; while it runs a commit lands in the checkout.
printf 'edited\n' > "$R/file"
printf 'new\n' > "$R/untracked"
git -C "$R" add file
cat > "$T/cmd.sh" <<EOF
#!/bin/bash
git -C "$R" status --porcelain > "$T/status-during"
cat file untracked > "$T/seen-before"
mkdir -p target && echo kept > target/cache
printf 'landed\n' > "$R/file" && git -C "$R" -c user.name=t -c user.email=t@t commit -qam landed
cat file > "$T/seen-after"
EOF
bash "$R/tools/snapshot-run.sh" t bash "$T/cmd.sh" > "$T/out"
[ "$(cat "$T/seen-before")" = "$(printf 'edited\nnew')" ] || fail "snapshot missed the working tree: $(cat "$T/seen-before")"
[ "$(cat "$T/seen-after")" = edited ] || fail "a commit landed mid-run reached the snapshot: $(cat "$T/seen-after")"
[ "$(cat "$T/status-during")" = "$(printf 'M  file\n?? untracked')" ] || fail "the checkout's index changed: $(cat "$T/status-during")"
grep -q "with the checkout's uncommitted changes" "$T/out" || fail "output does not say the tree was dirty: $(cat "$T/out")"

# A second run reuses the worktree, keeps ignored files, builds the new HEAD and says it is clean.
git -C "$R" status --porcelain | grep -q . && git -C "$R" add -A && git -C "$R" -c user.name=t -c user.email=t@t commit -qm rest
bash "$R/tools/snapshot-run.sh" t bash -c 'cat file; cat target/cache' > "$T/out2"
grep -qx landed "$T/out2" || fail "second run did not build HEAD: $(cat "$T/out2")"
grep -qx kept "$T/out2" || fail "ignored target files were removed"
grep -q "(clean)" "$T/out2" || fail "clean tree not reported: $(cat "$T/out2")"

# The kept worktree is locked, so a cleanup's `worktree remove --force` leaves it and its target files.
git -C "$R" worktree list --porcelain | grep -qx "locked deploy-t build cache (tools/snapshot-run.sh)" || fail "kept worktree is not locked: $(git -C "$R" worktree list --porcelain)"
if git -C "$R" worktree remove --force "$WHEEL_SNAPSHOT_ROOT/deploy-t" 2>/dev/null; then fail "a forced remove deleted the kept worktree"; fi
[ -f "$WHEEL_SNAPSHOT_ROOT/deploy-t/target/cache" ] || fail "a forced remove deleted the target files"

# A run that holds the lock refuses a second; the lock goes with the run that held it.
lockf -s -t 0 "$WHEEL_SNAPSHOT_ROOT/deploy-t.lock" bash -c 'touch "$1/held"; while [ -d "$1" ] && [ ! -e "$1/release" ]; do sleep 0.05; done' _ "$T" &
holder=$!
while [ ! -e "$T/held" ] && kill -0 "$holder" 2>/dev/null; do sleep 0.05; done
set +e; bash "$R/tools/snapshot-run.sh" t true 2> "$T/err"; rc=$?; set -e
[ "$rc" = 75 ] || fail "second run was not refused (exit $rc)"
grep -q "another deploy-t runs" "$T/err" || fail "refusal does not say why: $(cat "$T/err")"
touch "$T/release"; wait "$holder"
bash "$R/tools/snapshot-run.sh" t true > /dev/null || fail "the lock outlived the run that held it"

# A kept worktree deleted by hand is made again.
rm -rf "$WHEEL_SNAPSHOT_ROOT/deploy-t"
bash "$R/tools/snapshot-run.sh" t cat file > "$T/out3" || fail "a deleted kept worktree was not made again"
grep -qx landed "$T/out3" || fail "remade worktree is not at HEAD: $(cat "$T/out3")"
echo "snapshot-run: ok"
