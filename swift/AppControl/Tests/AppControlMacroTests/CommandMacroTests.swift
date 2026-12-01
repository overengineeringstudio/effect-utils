import SwiftSyntaxMacros
import SwiftSyntaxMacrosTestSupport
import XCTest
@testable import AppControlMacros

final class CommandMacroTests: XCTestCase {
    private let macros: [String: Macro.Type] = ["Command": CommandMacro.self]

    func testPrivateSynchronousCommandIsAccepted() {
        assertMacroExpansion(
            """
            @Command
            private func dismissToast() {}
            """,
            expandedSource: """
            private func dismissToast() {}
            """,
            macros: macros
        )
    }

    func testPublicCommandCannotBypassRevisionBoundary() {
        assertMacroExpansion(
            """
            @Command
            public func archive(id: String) {}
            """,
            expandedSource: """
            public func archive(id: String) {}
            """,
            diagnostics: [DiagnosticSpec(
                message: "@Command functions must be explicitly private instance methods.",
                line: 1, column: 1
            )],
            macros: macros
        )
    }

    func testInternalCommandIsNotImplicitlyPrivate() {
        assertMacroExpansion(
            """
            @Command
            func archive(id: String) {}
            """,
            expandedSource: """
            func archive(id: String) {}
            """,
            diagnostics: [DiagnosticSpec(
                message: "@Command functions must be explicitly private instance methods.",
                line: 1, column: 1
            )],
            macros: macros
        )
    }

    func testAsyncCommandRequiresTrackedTask() {
        assertMacroExpansion(
            """
            @Command
            private func sync() async throws {}
            """,
            expandedSource: """
            private func sync() async throws {}
            """,
            diagnostics: [DiagnosticSpec(
                message: "@Command cannot be async; start asynchronous work with task(_:work:).",
                line: 1, column: 1
            )],
            macros: macros
        )
    }
}
