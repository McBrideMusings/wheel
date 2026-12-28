#!/bin/bash
# Install and run the Wheel server this app carries. The app ships the server bundle as
# Contents/Helpers/<name>.wheelserver (not .app, so macOS does not treat it as a second app inside
# Wheel.app); this script copies it out of the app to
#   ~/Library/Application Support/<Wheel|Wheel Dev>/Server/Versions/<source hash>/<name>.app
# and runs that copy as its own launchd agent. macOS charges folder access to the program that
# asks, and a server inside Wheel.app is charged to Wheel; a copy outside it is Wheel Server.
#
#   wheel-server.sh start     copy this app's version if it is not there yet, and load the agent if
#                             launchd has no job for it. A job that is running is left alone
#                             (ADR-0020: a client deploy never restarts the server).
#   wheel-server.sh restart   make this app's version Current and run it: the owner's step. A running
#                             wheeld that has the server_reexec op re-executes itself in place
#                             (ADR-0063): terminals keep running, agents restart. Otherwise launchd
#                             restarts the job, which ends every terminal and agent. Once wheeld
#                             answers as this version, the one that ran before is deleted.
#   wheel-server.sh stop      unload the agent and keep it from loading at login.
#   wheel-server.sh rollbackable   print the version `rollback` would run and exit 0 when the agent
#                             is loaded and an older version than Current is kept (a restart that has
#                             not answered); else say why.
#   wheel-server.sh rollback  make that older version Current and run it.
#
# The agent's plist is ~/Library/LaunchAgents/<label>.plist, so launchd loads it at login with no
# app running, as the login item did before. It names .../Server/Current/<name>.app, a symlink that
# only `restart` moves, so a crash restart by KeepAlive never starts a version the owner has not
# asked for. A version folder is written once and never changed, so a running server's files stay.
# `start` and `restart` delete every version folder but the ones Current and Previous name, this
# app's, and any a process runs from.
set -euo pipefail

RES="$(cd "$(dirname "$0")" && pwd)"
APP="$(cd "$RES/../.." && pwd)"
field() { plutil -extract "$1" raw -o - "$RES/WheelDaemon.plist"; }
LABEL="$(field Label)"
INSTANCE="$(field Instance)"
LISTEN="$(field Listen)"
HASH="$(field SourceHash)"
NAME="$(field ServerName)"
ROOT="$HOME/Library/Application Support/${NAME% Server}/Server"
VERSION="$ROOT/Versions/$HASH"
CURRENT="$ROOT/Current"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"
say() { echo "$*"; }

# One run at a time per instance: the app's `start` at launch and a deploy's `restart` would
# otherwise each clear the other's staging copy in install_version.
if [ -z "${WHEEL_SERVER_LOCKED:-}" ]; then
  mkdir -p "$ROOT"
  WHEEL_SERVER_LOCKED=1 exec /usr/bin/lockf -k "$ROOT/.lock" /bin/bash "$0" "$@"
fi

loaded() { launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1; }

install_version() {
  [ -d "$VERSION/$NAME.app" ] && return 0
  mkdir -p "$ROOT/Versions"
  local stage="$ROOT/Versions/.staging-$$"
  rm -rf "$ROOT"/Versions/.staging-*
  mkdir -p "$stage"
  ditto "$APP/Contents/Helpers/$NAME.wheelserver" "$stage/$NAME.app"
  codesign --verify --strict "$stage/$NAME.app"
  # A folder that exists without the app is a failed earlier copy; a complete one is another run's.
  if [ -e "$VERSION" ] && [ ! -d "$VERSION/$NAME.app" ]; then rm -rf "$VERSION"; fi
  if [ -e "$VERSION" ]; then
    rm -rf "$stage"
  else
    mv "$stage" "$VERSION"
  fi
  [ -d "$VERSION/$NAME.app" ]
  say "copied the server ($HASH) to $VERSION"
}

# Moves Current to this version in one rename, so there is no moment without a Current.
point_current_here() {
  ln -sfn "Versions/$HASH" "$ROOT/.Current.new"
  mv -fh "$ROOT/.Current.new" "$CURRENT"
}

# Keeps the version Current pointed at before this one, in `Previous`, so `rollback` has somewhere
# to go. A restart onto the version that already is Current leaves it alone.
remember_previous() {
  local now
  now="$(readlink "$CURRENT" 2>/dev/null || true)"
  [ -n "$now" ] && [ "$now" != "Versions/$HASH" ] || return 0
  ln -sfn "$now" "$ROOT/.Previous.new"
  mv -fh "$ROOT/.Previous.new" "$ROOT/Previous"
}

# The hash a Current or Previous link names; empty without one.
named() { local to; to="$(readlink "$1" 2>/dev/null || true)"; echo "${to##*/}"; }

# Deletes every version folder but the ones still needed: Current's, Previous's (what `rollback`
# runs), this app's, and any a process has its program or working directory in. When lsof lists
# nothing, nothing is deleted.
prune_versions() {
  [ -d "$ROOT/Versions" ] || return 0
  local dir open keep v count=0
  dir="$(cd "$ROOT/Versions" && pwd -P)"
  open="$(/usr/sbin/lsof -w -d txt,cwd -Fn 2>/dev/null | sed 's|$|/|' || true)"
  [ -n "$open" ] || return 0
  keep=" $HASH $(named "$CURRENT") $(named "$ROOT/Previous") "
  # The open files are matched in the shell: a here-string writes a temp file, and on a full disk
  # that fails, which reads as "not open". The C locale makes the match several times faster.
  local LC_ALL=C
  # Case-insensitive, as the disk is: lsof spells a folder as it was first created.
  shopt -s nocasematch
  for v in "$dir"/*; do
    [ -d "$v" ] || continue
    [[ "$keep" != *" ${v##*/} "* ]] || continue
    [[ "$open" != *"n$v/"* ]] || continue
    if rm -rf "$v"; then count=$((count + 1)); fi
  done
  shopt -u nocasematch
  [ "$count" = 0 ] || say "deleted $count old server version(s)"
}

# Prints the hash `rollback` would run; returns 1 and says why when it cannot.
rollback_target() {
  loaded || { echo "$LABEL is not loaded, so it was stopped, not restarted" >&2; return 1; }
  local previous now
  previous="$(readlink "$ROOT/Previous" 2>/dev/null || true)"
  now="$(readlink "$CURRENT" 2>/dev/null || true)"
  [ -n "$previous" ] || { echo "no earlier version is kept" >&2; return 1; }
  [ -d "$ROOT/$previous/$NAME.app" ] || { echo "the earlier version $previous is gone" >&2; return 1; }
  [ "$previous" != "$now" ] || { echo "the earlier version is the one that runs now" >&2; return 1; }
  basename "$previous"
}

# Returns 0 when the plist on disk changed.
write_plist() {
  local next="$PLIST.new"
  mkdir -p "$(dirname "$PLIST")" "$HOME/Library/Logs/$INSTANCE"
  rm -f "$next"
  plutil -create xml1 "$next"
  plutil -insert Label -string "$LABEL" "$next"
  local args
  args="$(printf '["%s","--instance","%s","--listen","%s","--cli","%s","--path-from-login-shell"]' \
    "$CURRENT/$NAME.app/Contents/MacOS/wheeld" "$INSTANCE" "$LISTEN" "$APP/Contents/Helpers/wheel")"
  plutil -insert ProgramArguments -json "$args" "$next"
  plutil -insert RunAtLoad -bool true "$next"
  plutil -insert KeepAlive -bool true "$next"
  # Without it launchd runs wheeld, and every agent, shell and build it starts, in the throttled background band.
  plutil -insert ProcessType -string Interactive "$next"
  plutil -insert StandardOutPath -string "$HOME/Library/Logs/$INSTANCE/launchd.log" "$next"
  plutil -insert StandardErrorPath -string "$HOME/Library/Logs/$INSTANCE/launchd.log" "$next"
  if cmp -s "$next" "$PLIST" 2>/dev/null; then rm -f "$next"; return 1; fi
  mv -f "$next" "$PLIST"
}

bootstrap() {
  launchctl enable "$DOMAIN/$LABEL"
  launchctl bootstrap "$DOMAIN" "$PLIST"
}

wheel_cli() {
  "$APP/Contents/Helpers/wheel" --url "ws://$LISTEN/ws" \
    --token-file "$HOME/Library/Application Support/$INSTANCE/token" "$@"
}

# Waits up to 30 s for wheeld to answer as this version; leaves what it last said in `source`.
answers() {
  for _ in $(seq 300); do
    sleep 0.1
    source="$(wheel_cli status 2>/dev/null | plutil -extract host.source raw -o - - 2>/dev/null || true)"
    [ "$source" = "$HASH" ] && return 0
  done
  return 1
}

# wheeld answers as this version, so nothing rolls back to the one that ran before: delete Previous
# and the versions only it kept.
forget_previous() {
  rm -f "$ROOT/Previous"
  prune_versions
}

# After a launchd start: a wheeld that does not answer keeps Previous for `rollback`.
forget_previous_once_answered() {
  local source
  if answers; then
    forget_previous
  else
    echo "$LABEL has not answered as $HASH within 30 s (last: ${source:-no answer}); the earlier version is kept" >&2
  fi
}

# Ask the running wheeld to re-execute itself, then wait for it to answer as this version. Returns 1
# when it took no request (one built before server_reexec), so the caller restarts the job instead.
reexec() {
  local refused
  if ! refused="$(wheel_cli restart 2>&1 >/dev/null)"; then
    echo "$LABEL took no re-exec request (${refused:-no reason given}); restarting the job ends its terminals" >&2
    return 1
  fi
  local source
  answers && return 0
  echo "$LABEL took the re-exec but has not answered as $HASH within 30 s (last: ${source:-no answer})" >&2
  exit 1
}

case "${1:-}" in
  start)
    # Before the copy, so a disk the old versions filled has room for it.
    prune_versions
    install_version
    # Written even when a job runs (one the earlier app registered from inside its bundle, whose
    # program this build deleted), so a crash or the next login starts the copy. The running
    # process is not touched.
    [ -e "$CURRENT" ] || point_current_here
    write_plist || true
    if loaded; then
      say "$LABEL is running; left alone"
      exit 0
    fi
    bootstrap
    say "$LABEL loaded, running $(readlink "$CURRENT")"
    ;;
  restart)
    install_version
    remember_previous
    point_current_here
    prune_versions
    changed=0
    write_plist && changed=1
    # A job started from inside an app bundle (the earlier arrangement) or from a plist that has
    # since changed is replaced; launchd keeps the definition it was given.
    if loaded; then
      description="$(launchctl print "$DOMAIN/$LABEL")"
      if [ "$changed" = 1 ] || grep -q 'parent bundle identifier\|program = .*/Contents/Helpers/' <<<"$description"; then
        launchctl bootout "$DOMAIN/$LABEL"
        for _ in $(seq 50); do loaded || break; sleep 0.1; done
      fi
    fi
    if loaded && reexec; then
      say "$LABEL re-executed in place, running $HASH; terminals kept running"
      forget_previous
    elif loaded; then
      launchctl kickstart -k "$DOMAIN/$LABEL"
      say "$LABEL restarted, running $HASH"
      forget_previous_once_answered
    else
      bootstrap
      say "$LABEL loaded, running $HASH"
      forget_previous_once_answered
    fi
    ;;
  rollbackable)
    rollback_target
    ;;
  rollback)
    target="$(rollback_target)" || exit 1
    ln -sfn "Versions/$target" "$ROOT/.Current.new"
    mv -fh "$ROOT/.Current.new" "$CURRENT"
    launchctl kickstart -k "$DOMAIN/$LABEL"
    say "$LABEL rolled back to $target"
    ;;
  stop)
    launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true
    launchctl disable "$DOMAIN/$LABEL"
    say "$LABEL stopped and disabled"
    ;;
  *)
    echo "usage: wheel-server.sh start|restart|stop|rollbackable|rollback" >&2
    exit 2
    ;;
esac
