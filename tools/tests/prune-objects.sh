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
echo "prune-objects: ok"
