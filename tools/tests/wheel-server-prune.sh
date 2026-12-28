#!/bin/bash
# `wheel-server.sh start` and `restart` delete old server versions, keeping Current's, Previous's,
# the app's own and any a process runs from; a restart that answered drops Previous's too. Scratch
# HOME with a fake launchctl and wheel CLI.
#   bash tools/tests/wheel-server-prune.sh
set -euo pipefail

SRC="$(cd "$(dirname "$0")/../.." && pwd)/clients/gpui/server/wheel-server.sh"
T="$(mktemp -d)"
running=
trap '[ -z "$running" ] || kill "$running"; rm -rf "$T"' EXIT
export HOME="$T/home"
APPDIR="$T/App/Contents"
mkdir -p "$HOME" "$APPDIR/Resources" "$APPDIR/Helpers" "$T/bin"
cp "$SRC" "$APPDIR/Resources/wheel-server.sh"
PLIST="$APPDIR/Resources/WheelDaemon.plist"
plutil -create xml1 "$PLIST"
plutil -insert Label -string com.test.daemon "$PLIST"
plutil -insert Instance -string wheel-test "$PLIST"
plutil -insert Listen -string 127.0.0.1:1 "$PLIST"
plutil -insert SourceHash -string APP "$PLIST"
plutil -insert ServerName -string "Wheel Test Server" "$PLIST"
ROOT="$HOME/Library/Application Support/Wheel Test/Server"
for v in OLDER PREV CUR APP RUN STALE; do mkdir -p "$ROOT/Versions/$v/Wheel Test Server.app"; done
ln -s Versions/CUR "$ROOT/Current"
ln -s Versions/PREV "$ROOT/Previous"
cp /bin/sleep "$ROOT/Versions/RUN/wheeld"
codesign -s - -f "$ROOT/Versions/RUN/wheeld" 2>/dev/null
"$ROOT/Versions/RUN/wheeld" 60 &
running=$!

# launchctl: the job is loaded, and every other call succeeds. wheel: no re-exec, and `status`
# answers as the app's version.
cat >"$T/bin/launchctl" <<'STUB'
#!/bin/bash
[ "$1" != print ] || echo "program = x"
STUB
cat >"$APPDIR/Helpers/wheel" <<'STUB'
#!/bin/bash
case "$*" in *status) echo '{"host":{"source":"APP"}}' ;; *) exit 1 ;; esac
STUB
chmod +x "$T/bin/launchctl" "$APPDIR/Helpers/wheel"
export PATH="$T/bin:$PATH"

S="$APPDIR/Resources/wheel-server.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }
left() { ls "$ROOT/Versions" | tr '\n' ' '; }

bash "$S" start >/dev/null
[ "$(left)" = "APP CUR PREV RUN " ] || fail "start left $(left)"

# A shell that cannot write a here-string's temp file, as on a full disk, still keeps the running one.
full() { sandbox-exec -p '(version 1)(allow default)(deny file-write* (regex #"/sh-thd"))' /bin/bash "$@"; }
! full -c 'cat <<<x' >/dev/null 2>&1 || fail "the sandbox let a here-string through"
mkdir -p "$ROOT/Versions/STALE/Wheel Test Server.app"
full "$S" start >/dev/null 2>&1
[ "$(left)" = "APP CUR PREV RUN " ] || fail "start with no temp files left $(left)"

bash "$S" restart >/dev/null 2>&1
[ "$(left)" = "APP RUN " ] || fail "restart left $(left)"

kill "$running"
wait "$running" 2>/dev/null || true
running=
bash "$S" start >/dev/null
[ "$(left)" = "APP " ] || fail "start after the process ended left $(left)"
echo "ok: old versions deleted; Current, Previous, the app's and a running one kept, the version before gone after a restart"
