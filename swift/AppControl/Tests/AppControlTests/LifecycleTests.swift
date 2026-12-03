import Foundation
import Observation
import Testing
@testable import AppControl

@ControlSchema private struct Rejected: ControlFailure {
    let _tag: String
    let message: String
    let id: String
    var tag: String { _tag }
}

@Controllable(app: "lifecycle", errors: Rejected.self)
@MainActor @Observable private final class LifecycleModel {
    private var stars: [String: Bool] = [:]
    private var applies = 0
    private var rollbacks = 0
    /// Committed optimistic values.
    @Query private var state: [String: Bool] { stars }
    /// Number of optimistic applications.
    @Query private var applyCount: Int { applies }
    /// Number of rollback applications.
    @Query private var rollbackCount: Int { rollbacks }
    /// A typed failing cached query.
    @Query(refetch: "refresh") private func detail(id: String) async throws(Rejected) -> String {
        throw Rejected(_tag: "Rejected", message: "No detail", id: id)
    }
    /// A projection automatically preserves the source's async state.
    @Query(project: detail) private func decorated(_ detail: String, id: String) -> String { "\(id):\(detail)" }
    /// Keyed optimistic mutation with one rollback before the failure is published.
    @Command private func star(id: String, starred: Bool) -> TaskRef {
        let before = stars[id]
        applies += 1
        stars[id] = starred
        return task(key: id) { _ in
            try await Task.sleep(for: .milliseconds(20))
            throw Rejected(_tag: "Rejected", message: "No star", id: id)
        } rollback: {
            self.stars[id] = before
            self.rollbacks += 1
        }
    }
}

@Suite @MainActor struct LifecycleTests {
    @Test func keyedFlightSkipsApplyAndPublishesRollbackWithStructuredOutcome() async throws {
        let model = LifecycleModel()
        let first = try model.commands.star(id: "one", starred: true)
        let duplicate = try model.commands.star(id: "one", starred: true)
        #expect(first.result == duplicate.result)
        #expect(first.result.name == "star")
        #expect(model.queries.state.value["one"] == true)
        #expect(model.queries.applyCount.value == 1)
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.state.value["one"] == nil)
        #expect(model.queries.rollbackCount.value == 1)
        let outcome = try #require(model.control.latestTask(command: "star", key: "one"))
        #expect(outcome.status == "failed")
        #expect(outcome.error?.tag == "Rejected")
        #expect(outcome.error?.data?["id"] == .string("one"))
        #expect(model.queries.tasks.value.count == 1)
        let next = try model.commands.star(id: "one", starred: false)
        #expect(next.result.id != first.result.id)
        await model.control.stop()
        #expect(model.queries.rollbackCount.value == 2)
    }

    @Test func generatedRefetchAndParameterizedSnapshotsKeepDistinctInputs() async throws {
        let model = LifecycleModel()
        let frame = try await model.control.dispatch("app.snapshot", params: .object(["queries": .array([
            .object(["name": .string("detail"), "input": .object(["id": .string("one")])]),
            .object(["name": .string("detail"), "input": .object(["id": .string("two")])])
        ])]))
        #expect(frame["queries"].elements?.count == 2)
        #expect(frame["queries"].elements?.first?["input"]["id"] == .string("one"))
        _ = try await model.control.dispatch("app.idle")
        if case .failure(let error, _) = model.queries.decorated(id: "one").value {
            #expect(error.data?["id"] == .string("one"))
        } else { Issue.record("Expected projected typed failure") }
        _ = try model.commands.refresh(id: "one")
        if case .loading(_, let error) = model.queries.detail(id: "one").value {
            #expect(error?.tag == "Rejected")
        } else { Issue.record("Expected retained error during retry") }
        await model.control.stop()
    }

    @Test func pollingIsNotPendingWorkAndStopsWithScope() async throws {
        let control = AppControl(app: "poll")
        var ticks = 0
        var visible = false
        control.poll(every: .milliseconds(5), whileVisible: { visible }) { ticks += 1 }
        _ = try await control.dispatch("app.idle", params: .object(["timeoutMs": .number(0)]))
        try await Task.sleep(for: .milliseconds(20))
        #expect(ticks == 0)
        visible = true
        try await Task.sleep(for: .milliseconds(20))
        #expect(ticks > 0)
        await control.stop()
        let stopped = ticks
        try await Task.sleep(for: .milliseconds(20))
        #expect(ticks == stopped)
    }
}
