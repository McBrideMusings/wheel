#!/bin/bash
# `wheel-server.sh` keeps the version before Current in Previous until wheeld answers as the new one,
# and rolls back to it while it does not. Scratch HOME with a fake launchctl and wheel CLI.
#   bash tools/tests/wheel-server-rollback.sh
set -euo pipefail

SRC="$(cd "$(dirname "$0")/../.." && pwd)/clients/gpui/server/wheel-server.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export HOME="$T/home"
APPDIR="$T/App/Contents"
mkdir -p "$HOME" "$APPDIR/Resources" "$APPDIR/Helpers" "$T/bin"
cp "$SRC" "$APPDIR/Resources/wheel-server.sh"
PLIST="$APPDIR/Resources/WheelDaemon.plist"
plutil -create xml1 "$PLIST"
plutil -insert Label -string com.test.daemon "$PLIST"
plutil -insert Instance -string wheel-test "$PLIST"
plutil -insert Listen -string 127.0.0.1:1 "$PLIST"
plutil -insert SourceHash -string H2 "$PLIST"
plutil -insert ServerName -string "Wheel Test Server" "$PLIST"
ROOT="$HOME/Library/Application Support/Wheel Test/Server"
mkdir -p "$ROOT/Versions/H1/Wheel Test Server.app" "$ROOT/Versions/H2/Wheel Test Server.app"
ln -s Versions/H1 "$ROOT/Current"

# launchctl: `print` succeeds while $T/loaded exists; every other call is logged.
cat >"$T/bin/launchctl" <<EOF
#!/bin/bash
if [ "\$1" = print ]; then [ -e "$T/loaded" ] && echo "program = x" && exit 0; exit 1; fi
echo "\$*" >>"$T/launchctl.log"
EOF
# wheel: `status` answers as $T/source; `restart` (the re-exec) is taken only while $T/reexec exists.
cat >"$APPDIR/Helpers/wheel" <<EOF
#!/bin/bash
case "\$*" in
  *status) printf '{"host":{"source":"%s"}}\n' "\$(cat "$T/source")" ;;
  *restart) [ -e "$T/reexec" ] ;;
esac
EOF
# The 30 s wait for an answer takes no time.
printf '#!/bin/sh\n' >"$T/bin/sleep"
chmod +x "$T/bin/launchctl" "$T/bin/sleep" "$APPDIR/Helpers/wheel"
echo H1 >"$T/source"
export PATH="$T/bin:$PATH"
touch "$T/loaded"

S="$APPDIR/Resources/wheel-server.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }
current() { readlink "$ROOT/Current"; }
previous() { readlink "$ROOT/Previous" 2>/dev/null || echo none; }

[ "$(previous)" = none ] || fail "Previous exists before any restart"
bash "$S" rollbackable 2>"$T/why" && fail "rollbackable passed with no Previous"
grep -q "no earlier version" "$T/why" || fail "no reason for a missing Previous: $(cat "$T/why")"

# wheeld never answers as H2: H1 stays, for the rollback.
bash "$S" restart >/dev/null 2>"$T/why"
grep -q "has not answered as H2" "$T/why" || fail "no word of the missing answer: $(cat "$T/why")"
[ "$(current)" = Versions/H2 ] || fail "restart left Current at $(current)"
[ "$(previous)" = Versions/H1 ] || fail "restart left Previous at $(previous)"

bash "$S" restart >/dev/null 2>&1
[ "$(previous)" = Versions/H1 ] || fail "a restart onto the same version moved Previous to $(previous)"

[ "$(bash "$S" rollbackable)" = H1 ] || fail "rollbackable did not name H1"

: >"$T/launchctl.log"
bash "$S" rollback >/dev/null
[ "$(current)" = Versions/H1 ] || fail "rollback left Current at $(current)"
grep -q "kickstart -k" "$T/launchctl.log" || fail "rollback did not kickstart: $(cat "$T/launchctl.log")"

bash "$S" rollbackable 2>"$T/why" && fail "rollbackable passed when Previous is Current"
grep -q "runs now" "$T/why" || fail "wrong reason: $(cat "$T/why")"

# A re-exec that never answers fails and keeps H1.
touch "$T/reexec"
bash "$S" restart >/dev/null 2>&1 && fail "a re-exec with no answer passed"
[ "$(previous)" = Versions/H1 ] || fail "a failed re-exec left Previous at $(previous)"

# Once wheeld answers as H2, H1 and Previous go: after a re-exec, a kickstart and a first load.
echo H2 >"$T/source"
for how in reexec kickstart load; do
  mkdir -p "$ROOT/Versions/H1/Wheel Test Server.app"
  ln -sfn Versions/H1 "$ROOT/Current"
  case "$how" in
    reexec) touch "$T/reexec" ;;
    kickstart) rm "$T/reexec" ;;
    load) rm "$T/loaded" ;;
  esac
  bash "$S" restart >/dev/null 2>&1
  [ "$(previous)" = none ] || fail "$how left Previous at $(previous)"
  [ ! -e "$ROOT/Versions/H1" ] || fail "$how left the version that ran before"
  [ -d "$ROOT/Versions/H2" ] || fail "$how deleted the running version"
done

bash "$S" rollbackable 2>"$T/why" && fail "rollbackable passed for a stopped agent"
grep -q "stopped" "$T/why" || fail "wrong reason: $(cat "$T/why")"
echo "ok: Previous kept until wheeld answers, rollback moves Current, then the version before is deleted"
