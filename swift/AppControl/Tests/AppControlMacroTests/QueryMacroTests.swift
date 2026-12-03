import SwiftSyntax
import SwiftSyntaxBuilder
import SwiftSyntaxMacroExpansion
import SwiftSyntaxMacros
import SwiftSyntaxMacrosTestSupport
import XCTest
@testable import AppControlMacros

final class QueryMacroTests: XCTestCase {
    private let macros: [String: Macro.Type] = ["Query": QueryMacro.self]

    func testSynchronousParameterizedProjectionIsAccepted() {
        assertMacroExpansion(
            """
            @Query
            private func detailView(id: String) -> AsyncValue<Detail> { source(id: id) }
            """,
            expandedSource: """
            private func detailView(id: String) -> AsyncValue<Detail> { source(id: id) }
            """,
            macros: macros
        )
    }

    func testSynchronousZeroArgumentProjectionIsAccepted() {
        assertMacroExpansion(
            """
            @Query
            private func total() -> Int { 1 }
            """,
            expandedSource: """
            private func total() -> Int { 1 }
            """,
            macros: macros
        )
    }

    func testThrowingSynchronousProjectionIsRejected() {
        assertMacroExpansion(
            """
            @Query
            private func detailView(id: String) throws -> AsyncValue<Detail> { source(id: id) }
            """,
            expandedSource: """
            private func detailView(id: String) throws -> AsyncValue<Detail> { source(id: id) }
            """,
            diagnostics: [DiagnosticSpec(
                message: "Synchronous @Query functions must be nonthrowing; projected queries read committed values.",
                line: 1, column: 1
            )],
            macros: macros
        )
    }

    func testAsyncThrowingQueryRemainsAccepted() {
        assertMacroExpansion(
            """
            @Query
            private func itemDetail(id: String) async throws -> Detail { try await load(id) }
            """,
            expandedSource: """
            private func itemDetail(id: String) async throws -> Detail { try await load(id) }
            """,
            macros: macros
        )
    }

    func testComputedPropertyRemainsAccepted() {
        assertMacroExpansion(
            """
            @Query
            private var total: Int { 1 }
            """,
            expandedSource: """
            private var total: Int { 1 }
            """,
            macros: macros
        )
    }

    private func generatedMembers(_ source: String) throws -> String {
        let model = DeclSyntax(stringLiteral: source).cast(ClassDeclSyntax.self)
        let attribute = model.attributes.first!.as(AttributeSyntax.self)!
        let context = BasicMacroExpansionContext()
        let members = try ControllableMacro.expansion(
            of: attribute, providingMembersOf: model, conformingTo: [], in: context
        )
        XCTAssertTrue(context.diagnostics.isEmpty)
        return members.map(\.description).joined(separator: "\n")
            .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    func testParameterizedProjectionUsesDeclaredValueAndTypedInput() throws {
        let generated = try generatedMembers("""
        @Controllable(app: "test")
        final class Model {
            /// Render committed detail.
            @Query private func detailView(id: String) -> AsyncValue<Detail> { source(id: id) }
        }
        """)
        XCTAssertTrue(generated.contains("private struct _detailViewInput: ControlSchemaValue"))
        XCTAssertTrue(generated.contains("let id: String"))
        XCTAssertTrue(generated.contains("static var controlSchema: JSON { Schema.object([\"id\": (String).controlSchema]) }"))
        XCTAssertTrue(generated.contains("runtime.registerProjectedQuery(\"detailView\", description: \"Render committed detail.\", input: _detailViewInput.self, value: (AsyncValue<Detail>).self) { [unowned self] input in self.detailView(id: input.id) }"))
        XCTAssertTrue(generated.contains("public func detailView(id: String) -> Snapshot<AsyncValue<Detail>>"))
        XCTAssertTrue(generated.contains("model.control.readProjected(\"detailView\", input: _detailViewInput(id: id), value: (AsyncValue<Detail>).self)"))
        XCTAssertFalse(generated.contains("registerAsyncQuery"))
        XCTAssertFalse(generated.contains("refetchDetailView"))
        XCTAssertFalse(generated.contains("Snapshot<AsyncValue<AsyncValue<Detail>>>"))
    }

    func testZeroArgumentFunctionAndComputedPropertyUseDistinctPaths() throws {
        let generated = try generatedMembers("""
        @Controllable(app: "test")
        final class Model {
            /// Render total.
            @Query private func total() -> Int { 1 }
            /// Read count.
            @Query private var count: Int { 1 }
        }
        """)
        XCTAssertTrue(generated.contains("runtime.registerProjectedQuery(\"total\", description: \"Render total.\", input: EmptyInput.self, value: (Int).self) { [unowned self] input in self.total() }"))
        XCTAssertTrue(generated.contains("public func total() -> Snapshot<Int>"))
        XCTAssertTrue(generated.contains("model.control.readProjected(\"total\", input: EmptyInput(), value: (Int).self)"))
        XCTAssertTrue(generated.contains("runtime.registerQuery(\"count\", description: \"Read count.\") { [unowned self] in self.count }"))
        XCTAssertTrue(generated.contains("public var count: Snapshot<Int> { model.control.read(\"count\", as: (Int).self) }"))
        XCTAssertFalse(generated.contains("private struct _totalInput"))
    }

    func testAsyncQueryRetainsFetchAndRefetchGeneration() throws {
        let generated = try generatedMembers("""
        @Controllable(app: "test")
        final class Model {
            /// Fetch server detail.
            @Query private func itemDetail(id: String) async throws -> Detail { try await load(id) }
        }
        """)
        XCTAssertTrue(generated.contains("runtime.registerAsyncQuery(\"itemDetail\", description: \"Fetch server detail.\", input: _itemDetailInput.self, value: (Detail).self) { [unowned self] input in try await self.itemDetail(id: input.id) }"))
        XCTAssertTrue(generated.contains("public func itemDetail(id: String) -> Snapshot<AsyncValue<Detail>>"))
        XCTAssertTrue(generated.contains("model.control.readAsync(\"itemDetail\", input: _itemDetailInput(id: id), value: (Detail).self)"))
        XCTAssertTrue(generated.contains("private func refetchItemDetail(id: String) -> TaskRef"))
        XCTAssertTrue(generated.contains("control.refetch(\"itemDetail\", input: _itemDetailInput(id: id), value: (Detail).self)"))
        XCTAssertFalse(generated.contains("registerProjectedQuery"))
    }

    func testNamedRefetchRetainsPrivateTaskHelper() throws {
        let generated = try generatedMembers("""
        @Controllable(app: "test")
        final class Model {
            /// Fetch server detail with a public refresh command.
            @Query(refetch: "refetchDetail")
            private func itemDetail(id: String) async throws -> Detail { try await load(id) }
        }
        """)
        XCTAssertTrue(generated.contains("private func refetchItemDetail(id: String) -> TaskRef"))
        XCTAssertTrue(generated.contains("control.refetch(\"itemDetail\", input: _itemDetailInput(id: id), value: (Detail).self)"))
        XCTAssertTrue(generated.contains("public func refetchDetail(id: String) throws -> Receipt<TaskRef>"))
        XCTAssertTrue(generated.contains("runtime.registerCommand(\"refetchDetail\""))
    }
}
