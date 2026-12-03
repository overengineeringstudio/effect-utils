import Foundation
import Observation
import Testing
@testable import AppControl

@ControlSchema private enum Choice: String, Codable, CaseIterable { case first, second }
@ControlSchema private struct Nullable: Codable, Sendable {
    var label: String?
    var choice: Choice
}

@Controllable(app: "counter")
@MainActor @Observable private final class Counter {
    private var count = 0
    /// The committed counter projection.
    @Query private var value: Int { count }
    /// A cached server projection with an independently tracked lifetime.
    @Query private func detail(id: String) async throws -> String {
        try await Task.sleep(for: .milliseconds(20))
        if id == "missing" { throw ControlError("Missing", "No value") }
        return id
    }
    /// Parameterized rendered state shares the source cache and committed counter.
    @Query private func decorated(id: String) -> AsyncValue<String> {
        queries.detail(id: id).value.map { "\($0):\(queries.value.value)" }
    }
    /// A zero-argument projected function is callable and included in snapshots.
    @Query private func doubled() -> Int { queries.value.value * 2 }
    /// Several internal mutations publish one revision, even if the result is unit.
    @Command private func bump() { count += 1; count += 1 }
    /// Start a task whose failure remains visible after idle.
    @Command private func fail() -> TaskRef {
        task("failure") { _ in throw ControlError("Expected", "Rejected") }
    }
    /// Revalidate the typed query using its generated helper.
    @Command private func refetch(id: String) -> TaskRef { refetchDetail(id: id) }
}

@Suite @MainActor struct AppControlTests {
    @Test func exactSchemasPreserveNullAndRejectExtraFields() throws {
        let encoded = try JSON.encode(Nullable(label: nil, choice: .first))
        #expect(encoded["label"] == .null)
        #expect(encoded.fields?.keys.contains("label") == true)
        try Schema.validate(encoded, against: Nullable.controlSchema)
        #expect(throws: ControlError.self) { try Schema.validate(.object(["choice": .string("first")]), against: Nullable.controlSchema) }
        #expect(throws: ControlError.self) { try Schema.validate(.object(["label": .null, "choice": .string("third")]), against: Nullable.controlSchema) }
        #expect(throws: ControlError.self) { try Schema.validate(.object(["id": .number(0), "name": .string("x")]), against: TaskRef.controlSchema) }
        #expect(throws: ControlError.self) { try Schema.validate(.number(1), against: ControlUnit.controlSchema) }
    }
    @Test func handlesPublishOneCommittedFrame() async throws {
        let model = Counter()
        #expect(model.queries.value.revision == 0)
        let receipt = try model.commands.bump()
        #expect(receipt.revision == 1)
        #expect(model.queries.value.value == 2)
        #expect(model.queries.value.revision == receipt.revision)
        let frame = try await model.control.dispatch("app.snapshot", params: .object(["queries": .array([.string("value")])]))
        #expect(frame["revision"] == .number(1))
        #expect(frame["queries"].elements?.first?["value"] == .number(2))
        await model.control.stop()
    }
    @Test func asyncCacheDeduplicatesAndRetainsStaleValues() async throws {
        let model = Counter()
        #expect(model.queries.detail(id: "one").value.isLoading)
        #expect(model.queries.detail(id: "one").value.isLoading)
        let pending = try await model.control.dispatch("app.tasks")
        #expect(pending["value"].elements?.count == 1)
        _ = try await model.control.dispatch("app.idle")
        if case .success(let value) = model.queries.detail(id: "one").value { #expect(value == "one") }
        else { Issue.record("Expected success") }
        _ = try model.commands.refetch(id: "one")
        if case .loading(let previous, _) = model.queries.detail(id: "one").value { #expect(previous == "one") }
        else { Issue.record("Expected stale loading") }
        _ = try await model.control.dispatch("app.idle")
        await model.control.stop()
    }
    @Test func projectedQueriesReuseSourcesAndPublishAtCommandRevision() async throws {
        let model = Counter()
        #expect(model.queries.decorated(id: "one").value.isLoading)
        #expect(model.queries.detail(id: "one").value.isLoading)
        let pending = try await model.control.dispatch("app.tasks")
        #expect(pending["value"].elements?.count == 1)
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.decorated(id: "one").value.previous == "one:0")
        let receipt = try model.commands.bump()
        #expect(model.queries.decorated(id: "one").revision == receipt.revision)
        #expect(model.queries.decorated(id: "one").value.previous == "one:2")
        #expect(model.queries.detail(id: "one").value.previous == "one")
        #expect(model.queries.doubled().value == 4)
        let frame = try await model.control.dispatch("app.snapshot", params: .object(["queries": .array([.string("doubled")])]))
        #expect(frame["queries"].elements?.first?["value"] == .number(4))
        #expect(frame["revision"] == .number(Double(receipt.revision)))
        _ = try model.commands.refetch(id: "one")
        if case .loading(let previous, _) = model.queries.decorated(id: "one").value { #expect(previous == "one:2") }
        else { Issue.record("Expected projected stale loading") }
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.decorated(id: "missing").value.isLoading)
        _ = try await model.control.dispatch("app.idle")
        if case .failure(let error, let previous) = model.queries.decorated(id: "missing").value {
            #expect(error.tag == "Missing")
            #expect(previous == nil)
        } else { Issue.record("Expected unchanged projected source failure") }
        await model.control.stop()
    }
    @Test func projectionsPreserveStaleAndPrioritizeFailureAcrossSources() throws {
        let failure = ControlError("Rejected", "No")
        let mapped = AsyncValue<String>.failure(failure, previous: "cached").map { $0.uppercased() }
        let encoded = try JSON.encode(mapped)
        #expect(encoded["value"] == .string("CACHED"))
        #expect(encoded["stale"] == .bool(true))
        #expect(encoded["error"]["tag"] == .string("Rejected"))
        var calls = 0
        let empty = AsyncValue<String>.project(AsyncValue<Int>.loading(previous: nil), AsyncValue<String>.failure(failure, previous: "cached")) {
            calls += 1
            return "\($0):\($1)"
        }
        #expect(calls == 0)
        if case .failure(let error, let previous) = empty {
            #expect(error.tag == "Rejected")
            #expect(previous == nil)
        } else { Issue.record("Failure must take precedence over loading") }
        let retained = AsyncValue<String>.project(AsyncValue<Int>.loading(previous: 3), AsyncValue<String>.failure(failure, previous: "cached")) { "\($0):\($1)" }
        if case .failure(_, let previous) = retained { #expect(previous == "3:cached") }
        else { Issue.record("Expected projected stale failure") }
        let loading = AsyncValue<String>.project(AsyncValue<Int>.success(2), AsyncValue<String>.loading(previous: "old")) { "\($0):\($1)" }
        if case .loading(let previous, _) = loading { #expect(previous == "2:old") }
        else { Issue.record("Expected projected stale loading") }
        let success = AsyncValue<String>.project(AsyncValue<Int>.success(4), AsyncValue<String>.success("new")) { "\($0):\($1)" }
        if case .success(let value) = success { #expect(value == "4:new") }
        else { Issue.record("Expected projected success") }
    }
    @Test func idleReportsFailureInsteadOfThrowing() async throws {
        let model = Counter()
        _ = try model.commands.fail()
        let result = try await model.control.dispatch("app.idle")
        #expect(result["tasks"].elements?.first?["error"]["tag"] == .string("Expected"))
        #expect(result["tasks"].elements?.first?["status"] == .string("failed"))
        await model.control.stop()
    }
    @Test func asyncUnionIsClosedAndTypeDriven() throws {
        let initial = try JSON.encode(AsyncValue<String>.loading(previous: nil))
        #expect(initial == .object(["_tag": .string("Loading"), "stale": .bool(false)]))
        try Schema.validate(initial, against: AsyncValue<String>.controlSchema)
        #expect(throws: ControlError.self) {
            try Schema.validate(.object(["_tag": .string("Loading"), "stale": .bool(false), "value": .string("not allowed")]), against: AsyncValue<String>.controlSchema)
        }
        let error = try JSON.encode(AsyncValue<String>.failure(ControlError("Rejected", "No"), previous: "cached"))
        try Schema.validate(error, against: AsyncValue<String>.controlSchema)
        #expect(error["stale"] == .bool(true))
    }
    @Test func versionIsStableAndOwnerBuildQualified() {
        let model = Counter()
        let version = model.control.description(environment: ["APPCTL_BUILD_ID": "test-build"])["build"]["machineVersion"].text!
        #expect(version.hasPrefix("test-build-"))
        #expect(version.count == "test-build-".count + 12)
        #expect(model.control.description(environment: ["APPCTL_BUILD_ID": "test-build"])["build"]["machineVersion"] == .string(version))
    }
}
