// swift-tools-version: 6.0
// GENERATED; DO NOT EDIT. Input SHA256: e25ec7cbf8110495c384c21d4c88eacc3b601e25a82ecedb8b099519dd48cd6f
import PackageDescription
let package = Package(name: "Fixture", dependencies: [.package(name: "EffectContract", path: "../../../../..")], targets: [.target(name: "Fixture", dependencies: [.product(name: "EffectContract", package: "EffectContract")]), .testTarget(name: "ConformanceTests", dependencies: ["Fixture", .product(name: "EffectContract", package: "EffectContract")], resources: [.copy("vectors.json")])])
