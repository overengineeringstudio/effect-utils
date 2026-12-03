// swift-tools-version: 6.0
// GENERATED; DO NOT EDIT. Input SHA256: 3ce62f995c36a1e7649e89a18a5c4cdaf908fb7c3d951cc760f5da5edc69b6a1
import PackageDescription
let package = Package(name: "Fixture", dependencies: [.package(name: "EffectContract", path: "../../../../..")], targets: [.target(name: "Fixture", dependencies: [.product(name: "EffectContract", package: "EffectContract")]), .testTarget(name: "ConformanceTests", dependencies: ["Fixture", .product(name: "EffectContract", package: "EffectContract")], resources: [.copy("vectors.json")])])
