#!/bin/bash
# `linux-server.sh pages` against a stand-in ssh: this Mac's page files reach the host, their
# `replaced/` copies do not, and a Mac with no folder copies nothing.
#   bash tools/tests/linux-pages.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/mac" "$T/host"
# ssh [-o x]... host command: runs the command in the stand-in host's home.
cat >"$T/bin/ssh" <<SSH
#!/bin/bash
while [ "\$1" = -o ]; do shift 2; done
shift
cd "$T/host" && HOME="$T/host" sh -c "\$*"
SSH
chmod +x "$T/bin/ssh"
pages() { HOME="$T/mac" PATH="$T/bin:$PATH" WHEEL_LINUX_HOSTS=box bash "$ROOT/tools/linux-server.sh" pages; }
fail() { echo "FAIL: $*" >&2; exit 1; }

pages >"$T/out"
[ ! -e "$T/host/.wheel" ] || fail "a Mac with no page files wrote to the host"
echo "ok: no folder on the Mac, nothing copied"

mkdir -p "$T/mac/.wheel/page-files/replaced/1"
echo mine >"$T/mac/.wheel/page-files/wheel.css"
echo old >"$T/mac/.wheel/page-files/replaced/1/wheel.css"
pages >"$T/out"
[ "$(cat "$T/host/.wheel/page-files/wheel.css")" = mine ] || fail "the stylesheet did not reach the host"
[ ! -e "$T/host/.wheel/page-files/replaced" ] || fail "replaced copies reached the host"
echo "ok: page files copied, replaced/ left behind"

echo linked >"$T/own.js"
ln -s "$T/own.js" "$T/mac/.wheel/page-files/app.js"
ln -s "$T/nothing" "$T/mac/.wheel/page-files/links.js"
pages >"$T/out"
[ "$(cat "$T/host/.wheel/page-files/app.js")" = linked ] && [ ! -L "$T/host/.wheel/page-files/app.js" ] || fail "a linked file did not reach the host as a file"
[ ! -e "$T/host/.wheel/page-files/links.js" ] || fail "a link to nothing reached the host"
echo "ok: a linked file is copied, a link to nothing is skipped"
