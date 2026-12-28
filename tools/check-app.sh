#!/bin/bash
# Start the Mac app's bundle for a check: `check-app.sh <scratch HOME> <App.app> [args...]`. Under
# that HOME the app reads none of the person's paired hosts and keeps credentials in a file, never
# the login Keychain. exec keeps `$!` the app's own pid.
home=$1 bin=$2/Contents/MacOS/Wheel
shift 2
# An app built before servers.rs had that file puts "Keychain Not Found" on the person's screen.
grep -qa wheel-gpui-server-credentials.json "$bin" || { echo "refusing to launch $bin: missing, or built before the scratch-HOME credential file; rebuild with python3 clients/gpui/tools/build.py dev" >&2; exit 2; }
mkdir -p "$home"
HOME="$home" exec "$bin" "$@"
