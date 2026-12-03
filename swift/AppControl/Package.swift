// swift-tools-version: 6.0
import PackageDescription
import CompilerPluginSupport

let package = Package(
    name: "AppControl",
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [.library(name: "AppControl", targets: ["AppControl"])],
    dependencies: [.package(url: "https://github.com/swiftlang/swift-syntax.git", exact: "603.0.2")],
    targets: [
        .macro(name: "AppControlMacros", dependencies: [
            .product(name: "SwiftCompilerPlugin", package: "swift-syntax"),
            .product(name: "SwiftDiagnostics", package: "swift-syntax"),
            .product(name: "SwiftSyntax", package: "swift-syntax"),
            .product(name: "SwiftSyntaxBuilder", package: "swift-syntax"),
            .product(name: "SwiftSyntaxMacros", package: "swift-syntax")
        ]),
        .target(name: "AppControl", dependencies: ["AppControlMacros"]),
        .testTarget(name: "AppControlTests", dependencies: ["AppControl"]),
        .testTarget(name: "AppControlMacroTests", dependencies: ["AppControlMacros",
            .product(name: "SwiftSyntaxMacrosTestSupport", package: "swift-syntax")])
    ]
)
