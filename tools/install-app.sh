#!/bin/bash
# Build the GPUI Mac client and install it in /Applications while the running copy keeps running
# (ADR-0040).
#   install-app.sh release   /Applications/Wheel.app (com.piercemakes.wheel, wheeld on 7420)
#   install-app.sh dev       /Applications/Wheel Dev.app (com.piercemakes.wheel.dev, the DEV icon,
#                            the debug wheeld on 7422)
# clients/gpui/tools/build.py makes and signs the bundle (cargo only; no Swift or Xcode build
# runs), and tools/swap-app.sh puts it in place: the running app is
# stopped only for the two renames that swap the bundles, then relaunched. wheeld is left running:
# it runs from a copy in Application Support, outside the bundle, so the stop never reaches it, and
# the app offers a server restart itself when the bundled one differs (ADR-0020), except across a
# compatibility level change, where match-server-level.sh restarts it (ADR-0070). Output also goes
# to ~/Library/Logs/wheel/deploy-<variant>.log, which keeps the record when the pane that ran this
# goes away with the app.
set -euo pipefail

VARIANT="${1:-}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
case "$VARIANT" in
  release) DEST=/Applications/Wheel.app ;;
  dev) DEST="/Applications/Wheel Dev.app" ;;
  *) echo "usage: install-app.sh release|dev" >&2; exit 2 ;;
esac

# The swap stops the app this may be running inside; a hangup or a closed pipe from that pane
# must not stop the install half-way.
trap '' HUP PIPE
LOG_DIR="$HOME/Library/Logs/wheel"
LOG="$LOG_DIR/deploy-$VARIANT.log"
mkdir -p "$LOG_DIR"
exec > >(tee -a "$LOG") 2>&1
say() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*"; }
say "install-app $VARIANT from $ROOT"

[ "$("$ROOT/tools/signing-identity")" = - ] && say "warning: no Apple Development certificate in the keychain; signing ad hoc"
# wheeld, wheel and wheel-commands build in the repo's target directory and the client in its own, so
# the two cargo builds run at once; build.py's embed step then finds the server binaries built.
[ "$VARIANT" = release ] && CONFIGURATION=Release || CONFIGURATION=Debug
SERVER_LOG="$LOG_DIR/deploy-$VARIANT-server.log"
say "building wheeld, wheel and wheel-commands ($CONFIGURATION); cargo's output is in $SERVER_LOG"
bash "$ROOT/tools/build-server.sh" "$CONFIGURATION" >"$SERVER_LOG" 2>&1 &
server_pid=$!
GPUI_LOG="$LOG_DIR/deploy-$VARIANT-build.log"
say "building the GPUI client ($VARIANT); the build's output is in $GPUI_LOG"
# build.py's last line is the bundle it made; everything else it and its tools print is in the log.
gpui_status=0; python3 "$ROOT/clients/gpui/tools/build.py" "$VARIANT" >"$GPUI_LOG" 2>&1 || gpui_status=$?
server_status=0; wait "$server_pid" || server_status=$?
if [ "$server_status" -ne 0 ]; then
  tail -5 "$SERVER_LOG"
  say "wheeld build failed (see $SERVER_LOG); nothing was installed"
  exit 1
fi
if [ "$gpui_status" -ne 0 ]; then
  tail -5 "$GPUI_LOG"
  say "build failed (see $GPUI_LOG); nothing was installed"
  exit 1
fi
grep -E '^(warning: no Apple Development|embedded wheeld)' "$GPUI_LOG" || true
APP="$(tail -1 "$GPUI_LOG")"
[ -d "$APP" ] || { say "build.py did not name the bundle it made (last line: $APP)"; exit 1; }
say "built $APP"

bash "$ROOT/tools/swap-app.sh" "$APP" "$DEST"

bash "$ROOT/tools/match-server-level.sh" "$DEST"
