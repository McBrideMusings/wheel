#!/usr/bin/env bash
# Builds the shared chat library (crate wheel-chat, ADR-0067) for the iPhone, the simulator and the
# Mac, generates its Swift with UniFFI, and writes apple/WheelChat/Generated: the Swift source the
# WheelChat package compiles and WheelChatFFI.xcframework, the static libraries it links.
# Every script that builds the iPhone app or tests WheelKit runs this first. Each checkout builds
# into its own target/ and Generated/, so one branch never links another's library.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_TARGET_DIR="$root/target"
out="$root/apple/WheelChat/Generated"
# A generic-simulator build links both simulator architectures, so that slice holds both.
targets=(aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin)
lib=libwheel_chat.a
profile=release

cd "$root"
args=()
for t in "${targets[@]}"; do args+=(--target "$t"); done
# No MACOSX_DEPLOYMENT_TARGET: rustc applies it to the host proc macros too, and a proc macro
# linked with 15.0 fails to load ("mis-aligned LINKEDIT string pool").
IPHONEOS_DEPLOYMENT_TARGET=18.0 cargo build --quiet -p wheel-chat --lib --profile "$profile" "${args[@]}"
cargo build --quiet --manifest-path chat/bindgen/Cargo.toml --profile "$profile"

# Its own folder per run, so two runs in one checkout never delete each other's files.
stage="$(mktemp -d "$CARGO_TARGET_DIR/wheel-chat-swift.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
"$CARGO_TARGET_DIR/$profile/uniffi-bindgen" generate --library \
  "$CARGO_TARGET_DIR/aarch64-apple-darwin/$profile/$lib" --language swift --out-dir "$stage" >/dev/null

# Replaces a file only when its bytes changed, so an unchanged library leaves Xcode nothing to relink.
put() { mkdir -p "$(dirname "$2")"; cmp -s "$1" "$2" || cp "$1" "$2"; }

put "$stage/wheel_chat.swift" "$out/Sources/WheelChat/wheel_chat.swift"

# Written by hand, not with xcodebuild -create-xcframework: Turnstile's xcodebuild shim adds
# -jobs, which -create-xcframework refuses.
xcf="$out/WheelChatFFI.xcframework"
built() { echo "$CARGO_TARGET_DIR/$1/$profile/$lib"; }
lipo -create "$(built aarch64-apple-ios-sim)" "$(built x86_64-apple-ios)" -output "$stage/sim-$lib"
entries=""
for id in ios-arm64 ios-arm64_x86_64-simulator macos-arm64; do
  case "$id" in
    ios-arm64) src="$(built aarch64-apple-ios)"; platform=ios; variant=; archs="<string>arm64</string>" ;;
    ios-arm64_x86_64-simulator) src="$stage/sim-$lib"; platform=ios; variant=simulator
      archs="<string>arm64</string><string>x86_64</string>" ;;
    macos-arm64) src="$(built aarch64-apple-darwin)"; platform=macos; variant=; archs="<string>arm64</string>" ;;
  esac
  put "$src" "$xcf/$id/$lib"
  put "$stage/wheel_chatFFI.h" "$xcf/$id/Headers/wheel_chatFFI.h"
  put "$stage/wheel_chatFFI.modulemap" "$xcf/$id/Headers/module.modulemap"
  entries+="    <dict>
      <key>HeadersPath</key><string>Headers</string>
      <key>LibraryIdentifier</key><string>$id</string>
      <key>LibraryPath</key><string>$lib</string>
      <key>SupportedArchitectures</key><array>$archs</array>
      <key>SupportedPlatform</key><string>$platform</string>
${variant:+      <key>SupportedPlatformVariant</key><string>$variant</string>
}    </dict>
"
done
cat > "$stage/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>AvailableLibraries</key>
  <array>
$entries  </array>
  <key>CFBundlePackageType</key><string>XFWK</string>
  <key>XCFrameworkFormatVersion</key><string>1.0</string>
</dict>
</plist>
EOF
plutil -lint -s "$stage/Info.plist"
put "$stage/Info.plist" "$xcf/Info.plist"
echo "wheel-chat: $out"
