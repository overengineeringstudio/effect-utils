import Foundation
import Observation
import Testing
@testable import AppControl

@ControlSchema private struct DefaultFault: ControlFailure {
    let _tag: String
    let message: String
    let id: String
    var tag: String { _tag }
}
@ControlSchema private struct SpecificFault: ControlFailure {
    let _tag: String
    let message: String
    let code: Int
    var tag: String { _tag }
}

/// Explicit work-start and release signals, not guessed task scheduling delays.
@MainActor private final class WorkGate {
    var started: [Int] = []
    var keys: [String] = []
    var failures = 0
    var externalIdle = true
    private var releases: [Int: CheckedContinuation<Void, Never>] = [:]
    private var starts: [Int: CheckedContinuation<Void, Never>] = [:]

    func work(_ value: Int, key: String) async {
        started.append(value)
        keys.append(key)
        await withCheckedContinuation { continuation in
            releases[value] = continuation
            starts.removeValue(forKey: value)?.resume()
        }
    }
    func waitForStart(_ value: Int) async {
        if started.contains(value) { return }
        await withCheckedContinuation { starts[value] = $0 }
    }
    func release(_ value: Int) { releases.removeValue(forKey: value)?.resume() }
}

@Controllable(app: "parity", errors: DefaultFault.self)
@MainActor @Observable private final class ParityModel {
    private let state = ControlState<[String: Int]>([:])
    private let gate: WorkGate
    init(gate: WorkGate) { self.gate = gate }

    /// Visible state includes pending overlays over the latest committed state.
    @Query private var values: [String: Int] { state.value }
    /// A keyed intent is serialized; the server receives the library-owned idempotency key.
    @Command private func write(key: String, value: Int) -> TaskRef {
        task(key: key, optimistic: state.patch { $0[key] = value }) { context in
            await self.gate.work(value, key: context.idempotencyKey)
            if self.gate.failures > 0 {
                self.gate.failures -= 1
                throw DefaultFault(_tag: "Rejected", message: "Try again", id: key)
            }
            self.state.commit { $0[key] = value }
        }
    }
    /// An authoritative unrelated update must survive overlay settlement.
    @Command private func marker(value: Int) { state.commit { $0["marker"] = value } }
    /// The app's default failure schema applies to synchronous commands.
    @Command private func reject() throws(DefaultFault) { throw DefaultFault(_tag: "Default", message: "Default error", id: "one") }
    /// A declaration can select another failure schema.
    @Command(errors: SpecificFault.self) private func rejectSpecific() throws(SpecificFault) { throw SpecificFault(_tag: "Specific", message: "Specific error", code: 7) }
    /// An incompatible failure is rejected at the command boundary.
    @Command private func rejectInvalid() throws(SpecificFault) { throw SpecificFault(_tag: "Wrong", message: "Wrong schema", code: 7) }
    /// Async queries use the app default schema.
    @Query private func detail() async throws(DefaultFault) -> Int { throw DefaultFault(_tag: "Default", message: "Default query", id: "one") }
    /// Async queries can override the default.
    @Query(refetch: "refreshSpecific", errors: SpecificFault.self) private func specific() async throws(SpecificFault) -> Int { throw SpecificFault(_tag: "Specific", message: "Specific query", code: 7) }
    /// Projected queries inherit their source's failure schema.
    @Query(project: specific) private func projected(_ value: Int) -> Int { value + 1 }
}

@Suite @MainActor struct ParityTests {
    @Test func changedInputStacksOverlayAndSerializesBehindPriorWork() async throws {
        let gate = WorkGate()
        let model = ParityModel(gate: gate)
        let first = try model.commands.write(key: "same", value: 1).result
        await gate.waitForStart(1)
        let changed = try model.commands.write(key: "same", value: 2).result
        let joined = try model.commands.write(key: "same", value: 2).result
        #expect(changed == joined)
        #expect(changed != first)
        #expect(gate.started == [1])
        #expect(model.queries.values.value["same"] == 2)
        #expect(model.queries.tasks.value.filter { $0.status == "pending" }.count == 2)
        do {
            _ = try await model.control.dispatch("app.idle", params: .object(["timeoutMs": .number(0)]))
            Issue.record("Queued work must prevent idle")
        } catch { #expect((error as? ControlError)?.tag == "NotIdle") }
        gate.release(1)
        await gate.waitForStart(2)
        #expect(model.queries.values.value["same"] == 2)
        #expect(gate.keys[0] != gate.keys[1])
        gate.release(2)
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.values.value["same"] == 2)
        await model.control.stop()
    }

    @Test func overlaysRebaseAndDropOnlyTheirOwnIntent() async throws {
        let gate = WorkGate()
        let model = ParityModel(gate: gate)
        _ = try model.commands.write(key: "a", value: 10)
        _ = try model.commands.write(key: "b", value: 20)
        await gate.waitForStart(10)
        await gate.waitForStart(20)
        _ = try model.commands.marker(value: 99)
        #expect(model.queries.values.value == ["a": 10, "b": 20, "marker": 99])
        gate.failures = 1
        gate.release(10)
        _ = try await model.control.dispatch("app.wait", params: .object([
            "query": .string("values"), "predicate": .object(["pointer": .string("/a"), "op": .string("exists"), "value": .bool(false)])
        ]))
        #expect(model.queries.values.value == ["b": 20, "marker": 99])
        gate.release(20)
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.values.value == ["b": 20, "marker": 99])
        await model.control.stop()
    }

    @Test func identicalFailedIntentReusesKeyButSuccessAndChangedInputDoNot() async throws {
        let gate = WorkGate()
        let model = ParityModel(gate: gate)
        gate.failures = 1
        _ = try model.commands.write(key: "one", value: 1)
        await gate.waitForStart(1)
        gate.release(1)
        _ = try await model.control.dispatch("app.idle")
        let original = try #require(model.control.latestTask(command: "write", key: "one"))
        _ = try model.commands.write(key: "one", value: 1)
        let repeated = try #require(model.control.latestTask(command: "write", key: "one"))
        #expect(repeated.idempotencyKey == original.idempotencyKey)
        // Clear only the test's start signal; the task is a new attempt of the same input.
        gate.started.removeAll()
        await gate.waitForStart(1)
        #expect(gate.keys[0] == gate.keys[1])
        gate.release(1)
        _ = try await model.control.dispatch("app.idle")
        _ = try model.commands.write(key: "one", value: 1)
        let afterSuccess = try #require(model.control.latestTask(command: "write", key: "one"))
        #expect(afterSuccess.idempotencyKey != repeated.idempotencyKey)
        gate.started.removeAll()
        await gate.waitForStart(1)
        gate.failures = 1
        gate.release(1)
        _ = try await model.control.dispatch("app.idle")
        _ = try model.commands.write(key: "one", value: 2)
        let changed = try #require(model.control.latestTask(command: "write", key: "one"))
        #expect(changed.idempotencyKey != afterSuccess.idempotencyKey)
        await gate.waitForStart(2)
        gate.release(2)
        _ = try await model.control.dispatch("app.idle")
        await model.control.stop()
    }

    @Test func appDefaultsAndDeclarationOverridesValidateErrorsAndDescribeSchemas() async throws {
        let model = ParityModel(gate: WorkGate())
        for (command, tag) in [("reject", "Default"), ("rejectSpecific", "Specific"), ("rejectInvalid", "TaskFailed")] {
            do {
                _ = try await model.control.dispatch("app.invoke", params: .object(["name": .string(command)]))
                Issue.record("Expected failure")
            } catch { #expect((error as? ControlError)?.tag == tag) }
        }
        _ = model.queries.detail()
        _ = model.queries.specific()
        _ = try await model.control.dispatch("app.idle")
        let description = model.control.description()
        for (name, value) in [("detail", model.queries.detail().value), ("specific", model.queries.specific().value), ("projected", model.queries.projected().value)] {
            let op = try #require(description["ops"].elements?.first { $0["name"] == .string(name) })
            try Schema.validate(try JSON.encode(value), against: op["output"]["properties"]["value"])
            if case .failure(let error, _) = value { #expect(error.data != nil) }
            else { Issue.record("Expected typed async failure") }
        }
        let lazy = try #require(model.control.latestTask(command: "specific.fetch"))
        #expect(lazy.error?.tag == "Specific")
        #expect(lazy.error?.data?["code"] == .number(7))
        _ = try model.commands.refreshSpecific()
        _ = try await model.control.dispatch("app.idle")
        let refreshed = try #require(model.control.latestTask(command: "specific.fetch"))
        #expect(refreshed.error?.tag == "Specific")
        #expect(refreshed.error?.data?["code"] == .number(7))
        await model.control.stop()
    }

    @Test func externalIdleIsSampledWithPendingTasksAndLazyReturnQueries() async throws {
        let gate = WorkGate()
        let model = ParityModel(gate: gate)
        var samples = 0
        model.control.setExternalIdle { samples += 1; return gate.externalIdle }
        gate.externalIdle = false
        do {
            _ = try await model.control.dispatch("app.idle", params: .object(["timeoutMs": .number(0)]))
            Issue.record("External settlement is not idle")
        } catch { #expect((error as? ControlError)?.tag == "NotIdle") }
        #expect(samples == 1)
        _ = try model.commands.write(key: "one", value: 1)
        await gate.waitForStart(1)
        do {
            _ = try await model.control.dispatch("app.idle", params: .object(["timeoutMs": .number(0)]))
            Issue.record("Tracked work is not idle")
        } catch { #expect((error as? ControlError)?.tag == "NotIdle") }
        #expect(samples == 1)
        gate.externalIdle = true
        gate.release(1)
        _ = try await model.control.dispatch("app.idle", params: .object(["returnQueries": .array([.string("detail")])]))
        #expect(samples > 1)
        #expect(model.queries.tasks.value.allSatisfy { $0.status != "pending" })
        await model.control.stop()
    }

    @Test func transformsStackInIssueOrderAndRebaseOverCommittedUpdates() {
        let state = ControlState("base")
        let first = state.patch { $0 += "A" }
        let second = state.patch { $0 += "B" }
        let a = UUID(), b = UUID()
        first.install(a); second.install(b)
        #expect(state.value == "baseAB")
        state.commit { $0 = "new" }
        #expect(state.value == "newAB")
        first.remove(a)
        #expect(state.value == "newB")
        second.remove(b)
        #expect(state.value == "new")
    }
}
