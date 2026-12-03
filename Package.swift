// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "EffectContract",
    products: [.library(name: "EffectContract", targets: ["EffectContract"])],
    targets: [.target(name: "EffectContract", path: "packages/@overeng/effect-swift/swift/Sources/EffectContract")]
)
