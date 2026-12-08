// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "WheelKit",
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [
        .library(name: "WheelKit", targets: ["WheelKit"]),
    ],
    dependencies: [
        .package(path: "../WheelChat"),
    ],
    targets: [
        .target(name: "WheelKit", dependencies: [.product(name: "WheelChat", package: "WheelChat")]),
        .testTarget(name: "WheelKitTests", dependencies: ["WheelKit", .product(name: "WheelChat", package: "WheelChat")]),
    ]
)
