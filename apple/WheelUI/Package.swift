// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "WheelUI",
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [
        .library(name: "WheelUI", targets: ["WheelUI"]),
    ],
    dependencies: [
        .package(path: "../WheelKit"),
        .package(path: "../WheelChat"),
        .package(path: "../WheelLuau"),
        .package(url: "https://github.com/gonzalezreal/textual.git", exact: "0.5.0"),
        // The collection view layout under the iPhone's chat: self-sizing rows that keep the view's place (MIT).
        .package(url: "https://github.com/ekazaev/ChatLayout.git", exact: "2.5.2"),
        // The iPhone's dictation and voice mode: Parakeet TDT 0.6b v3 and Silero VAD on Core ML (docs/voice-mode/stt-engines.md).
        // The Mac's run in Rust in the GPUI client (ADR-0056), so only iOS builds it.
        .package(url: "https://github.com/FluidInference/FluidAudio.git", exact: "0.18.4"),
    ],
    targets: [
        .target(
            name: "WheelUI",
            dependencies: [
                "WheelKit",
                .product(name: "WheelChat", package: "WheelChat"),
                "WheelLuau",
                .product(name: "Textual", package: "textual"),
                .product(name: "ChatLayout", package: "ChatLayout", condition: .when(platforms: [.iOS])),
                .product(name: "FluidAudio", package: "FluidAudio", condition: .when(platforms: [.iOS])),
            ]
        ),
        .testTarget(name: "WheelUITests", dependencies: ["WheelUI", .product(name: "WheelLuau", package: "WheelLuau")]),
    ]
)
