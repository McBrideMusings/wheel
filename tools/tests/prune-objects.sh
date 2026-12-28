#!/bin/sh
# prune-objects.py keeps the object file a binary reads and deletes one none reads.
set -eu
[ "$(uname)" = Darwin ] || exit 0
tools="$(cd "$(dirname "$0")/.." && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
mkdir "$dir/deps"
echo 'int main(void) { return 0; }' > "$dir/main.c"
cc -g -c "$dir/main.c" -o "$dir/deps/read.o"
cc "$dir/deps/read.o" -o "$dir/deps/bin"
cp "$dir/deps/read.o" "$dir/deps/stale.o"
python3 "$tools/prune-objects.py" "$dir/deps" >/dev/null
[ -f "$dir/deps/read.o" ] || { echo "FAIL: deleted the object the binary reads"; exit 1; }
[ ! -e "$dir/deps/stale.o" ] || { echo "FAIL: kept an object no binary reads"; exit 1; }

# A binary it cannot read in full stops it before it deletes anything.
cp "$dir/deps/read.o" "$dir/deps/stale.o"
head -c "$(($(wc -c < "$dir/deps/bin") / 2))" "$dir/deps/bin" > "$dir/deps/cut"
chmod +x "$dir/deps/cut"
! python3 "$tools/prune-objects.py" "$dir/deps" >/dev/null 2>&1 || { echo "FAIL: passed a cut binary"; exit 1; }
[ -f "$dir/deps/stale.o" ] || { echo "FAIL: deleted with a binary unread"; exit 1; }
rm "$dir/deps/cut"

# While it waits for the build lock it holds no other, as cargo does. It announces each lock
# before asking for it, so this waits on that line and on no clock.
python3 - "$tools/prune-objects.py" "$dir/deps" <<'PY'
import fcntl, pathlib, subprocess, sys
script, deps = sys.argv[1], pathlib.Path(sys.argv[2])
announce = """
import fcntl, os, runpy, sys
real = fcntl.flock
def flock(file, how):
    print(os.path.basename(file.name), flush=True)
    real(file, how)
fcntl.flock = flock
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name='__main__')
"""
build = open(deps.parent / '.cargo-build-lock', 'a')
fcntl.flock(build, fcntl.LOCK_EX)
prune = subprocess.Popen([sys.executable, '-c', announce, script, str(deps)],
                         stdout=subprocess.PIPE, text=True)
try:
    while (line := prune.stdout.readline().strip()) != '.cargo-build-lock':
        assert line, 'FAIL: never asked for the build lock'
    artifacts = open(deps.parent / '.cargo-lock', 'a')
    try:
        fcntl.flock(artifacts, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit('FAIL: holds .cargo-lock while waiting for the build lock')
    fcntl.flock(artifacts, fcntl.LOCK_UN)
    fcntl.flock(build, fcntl.LOCK_UN)
    prune.communicate(timeout=60)
    assert prune.returncode == 0, 'FAIL: did not finish once the build lock was free'
finally:
    prune.kill()
PY
echo "prune-objects: ok"
