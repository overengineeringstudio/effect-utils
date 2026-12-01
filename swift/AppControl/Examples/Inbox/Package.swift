// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Inbox",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "Inbox", targets: ["Inbox"]),
        .executable(name: "InboxHeadless", targets: ["InboxHeadless"]),
        .executable(name: "InboxRenderCheck", targets: ["InboxRenderCheck"])
    ],
    dependencies: [.package(path: "../..")],
    targets: [
        .target(name: "InboxDomain", dependencies: [.product(name: "AppControl", package: "AppControl")], resources: [.copy("Fixtures")]),
        .executableTarget(name: "Inbox", dependencies: ["InboxDomain", .product(name: "AppControl", package: "AppControl")]),
        .executableTarget(name: "InboxHeadless", dependencies: ["InboxDomain", .product(name: "AppControl", package: "AppControl")]),
        .executableTarget(name: "InboxRenderCheck", dependencies: ["InboxDomain", .product(name: "AppControl", package: "AppControl")], swiftSettings: [.define("INBOX_RENDER_CHECK")]),
        .testTarget(name: "InboxTests", dependencies: ["InboxDomain", .product(name: "AppControl", package: "AppControl")])
    ]
)
