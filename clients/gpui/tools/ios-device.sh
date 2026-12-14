#!/usr/bin/env bash
# Builds the GPUI iPhone app (ios/) for a real iPhone, signs it, installs it and, given KEY=VALUE
# arguments, launches it with them as its environment (`ios-device.sh WHEEL_IOS_SCREEN=plugin ...`).
# DEVICE (the phone's UDID, `xcrun devicectl list devices`) and IOS_DEVELOPMENT_TEAM (the Apple team
# id) are read from ~/.claude/.env when unset. Run it where the login keychain is unlocked (a
# terminal on the Mac, not an ssh session), or codesign fails with errSecInternalComponent.
set -euo pipefail
gpui="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ -f "$HOME/.claude/.env" ] && { set -a; . "$HOME/.claude/.env"; set +a; }
DEVICE="${DEVICE:-${WHEEL_IOS_DEVICE:-}}"
[ -n "$DEVICE" ] || { echo "set DEVICE to the phone's UDID (xcrun devicectl list devices)" >&2; exit 2; }
[ -n "${IOS_DEVELOPMENT_TEAM:-}" ] || { echo "set IOS_DEVELOPMENT_TEAM (the Apple team id)" >&2; exit 2; }
BUNDLE=com.piercemakes.wheel.gpui
TARGET=aarch64-apple-ios
DD="$gpui/target/ios/device"

IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo +stable build --manifest-path "$gpui/Cargo.toml" -p wheel-ios --target "$TARGET"
xcodegen generate --spec "$gpui/ios/host/project.yml"
xcodebuild -quiet -project "$gpui/ios/host/WheelGPUI.xcodeproj" -scheme WheelGPUI -configuration Debug \
  -destination generic/platform=iOS -derivedDataPath "$DD" -allowProvisioningUpdates \
  DEVELOPMENT_TEAM="$IOS_DEVELOPMENT_TEAM" CODE_SIGN_STYLE=Automatic \
  WHEEL_IOS_LIB_DIR="$gpui/target/$TARGET/debug" ARCHS=arm64 build
xcrun devicectl device install app --device "$DEVICE" "$DD/Build/Products/Debug-iphoneos/WheelGPUI.app"

[ $# -gt 0 ] || exit 0
env_json="$(python3 -c 'import json,sys; print(json.dumps(dict(a.split("=",1) for a in sys.argv[1:])))' "$@")"
out="$(xcrun devicectl device process launch --terminate-existing --device "$DEVICE" \
  --environment-variables "$env_json" "$BUNDLE" 2>&1)" && code=0 || code=$?
printf '%s\n' "$out"
case "$code:$out" in
  0:*) ;;
  *"could not be unlocked"* | *Locked*) echo "installed; the launch failed because the phone is locked" >&2 ;;
esac
exit "$code"
