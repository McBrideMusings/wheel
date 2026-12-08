#!/bin/bash
# Drives tools/match-server-level.sh against a fake app: a stub CLI answering status as a wheeld at
# a given level (or not at all) and a stub wheel-server.sh that records a restart.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
APP="$TMP/Wheel.app"
mkdir -p "$APP/Contents/Resources" "$APP/Contents/Helpers"
INFO="$APP/Contents/Resources/WheelDaemon.plist"
plutil -create xml1 "$INFO"
plutil -insert Listen -string 127.0.0.1:1 "$INFO"
plutil -insert Instance -string wheel "$INFO"
plutil -insert Compat -integer 9 "$INFO"
cat >"$APP/Contents/Helpers/wheel" <<'EOF'
#!/bin/bash
[ -n "${FAKE_STATUS:-}" ] || exit 7
echo "$FAKE_STATUS"
EOF
cat >"$APP/Contents/Resources/wheel-server.sh" <<EOF
#!/bin/bash
echo "\$1" >>"$TMP/restarts"
EOF
chmod +x "$APP/Contents/Helpers/wheel" "$APP/Contents/Resources/wheel-server.sh"

failed=0
check() {
  local name="$1" status="$2" want_line="$3" want_restarts="$4"
  rm -f "$TMP/restarts"
  local out
  out="$(FAKE_STATUS="$status" bash "$HERE/match-server-level.sh" "$APP")"
  local restarts=0
  [ -f "$TMP/restarts" ] && restarts="$(grep -c restart "$TMP/restarts")"
  if [[ "$out" == *"$want_line"* ]] && [ "$restarts" = "$want_restarts" ]; then
    echo "ok   $name"
  else
    echo "FAIL $name: printed '$out', restarts $restarts"
    failed=$((failed + 1))
  fi
}

check "no wheeld answering is left to the app" "" "no wheeld answers" 0
check "a wheeld at the app's level keeps running" '{"compat": 9}' "at level 9, the app's; left running" 0
check "a wheeld behind the app's level is restarted" '{"compat": 8}' "at level 8 and the app needs 9" 1
check "a wheeld ahead of the app's level is restarted" '{"compat": 10}' "at level 10 and the app needs 9" 1
check "a wheeld from before levels is level 0 and restarted" '{"protocol": 3}' "at level 0 and the app needs 9" 1
[ "$failed" = 0 ] && echo "5 passed" || { echo "$failed failed"; exit 1; }
