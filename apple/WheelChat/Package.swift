// swift-tools-version: 6.2
import PackageDescription

// The shared chat library (crate wheel-chat, ADR-0067) as Swift. Everything under Generated/ is
// written by tools/build-chat-lib.sh, which every iPhone build and WheelKit test run calls first.
let package = Package(
    name: "WheelChat",
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [
        .library(name: "WheelChat", targets: ["WheelChat"]),
    ],
    targets: [
        .binaryTarget(name: "WheelChatFFI", path: "Generated/WheelChatFFI.xcframework"),
        .target(name: "WheelChat", dependencies: ["WheelChatFFI"], path: "Generated/Sources/WheelChat"),
    ]
)
