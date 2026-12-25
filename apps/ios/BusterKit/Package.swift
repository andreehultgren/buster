// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "BusterKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "BusterKit", targets: ["BusterKit"]),
        .library(name: "BusterRemoteUI", targets: ["BusterRemoteUI"]),
    ],
    targets: [
        // Wire models + HTTP/WebSocket client for busterd.
        .target(name: "BusterKit"),
        // SwiftUI screens for the iOS remote (also type-checks on macOS).
        .target(name: "BusterRemoteUI", dependencies: ["BusterKit"]),
        // Mac-side smoke test against a running busterd (uses ~/.buster/local-token).
        .executableTarget(name: "buster-smoke", dependencies: ["BusterKit"]),
    ]
)
