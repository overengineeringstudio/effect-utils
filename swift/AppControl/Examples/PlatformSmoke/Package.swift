// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "PlatformSmoke",
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [.library(name: "PlatformSmoke", targets: ["PlatformSmoke"])],
    dependencies: [.package(path: "../..")],
    targets: [.target(name: "PlatformSmoke", dependencies: [.product(name: "AppControl", package: "AppControl")])]
)
