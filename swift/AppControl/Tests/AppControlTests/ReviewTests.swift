import Foundation
import Observation
import Testing
@testable import AppControl

@ControlSchema private struct ReviewFault: ControlFailure {
    let _tag: String
    let message: String
    let code: Int
    var tag: String { _tag }
}

@MainActor final class ReviewGate {
    private var release: CheckedContinuation<Void, Never>?
    private var start: CheckedContinuation<Void, Never>?
    private var started = false
    func wait() async {
        await withCheckedContinuation { release = $0; started = true; start?.resume(); start = nil }
    }
    func waitForStart() async {
        if started { return }
        await withCheckedContinuation { start = $0 }
    }
    func finish() { release?.resume(); release = nil }
}

@MainActor private final class ReviewModel: ControlModel {
    let control = AppControl(app: "scene-review")
}

@Suite @MainActor struct ReviewTests {
    @Test func rpcErrorsCarryTheCompleteStructuredError() {
        let failures: [(ControlError, Int)] = [
            (ControlError("UnknownOp", "missing"), -32601),
            (ControlError("RemoteRejected", "Rejected", data: .object(["id": .string("item-1")])), -32000),
        ]
        for (error, code) in failures {
            let reply = ControlTransport.errorReply(id: .string("request-1"), error: error)
            #expect(reply["jsonrpc"] == .string("2.0"))
            #expect(reply["id"] == .string("request-1"))
            #expect(reply["error"]["code"] == .number(Double(code)))
            #expect(reply["error"]["message"] == .string(error.message))
            #expect(reply["error"]["data"]["tag"] == .string(error.tag))
            #expect(reply["error"]["data"]["message"] == .string(error.message))
            #expect(reply["error"]["data"].fields?["data"] == error.data)
        }
    }

    @Test func undeclaredAndMismatchedFailuresUseCanonicalFallbackWithoutData() async throws {
        let error = ReviewFault(_tag: "Review", message: "Rejected", code: 9)
        let schemas: [JSON?] = [nil, String.controlSchema]
        for schema in schemas {
            let control = AppControl(app: "fallback", errors: schema)
            control.registerCommand("reject", description: "Reject input", input: EmptyInput.self, output: ControlUnit.self) { _ in throw error }
            do {
                let _: Receipt<ControlUnit> = try control.invoke("reject", input: EmptyInput(), output: ControlUnit.self)
                Issue.record("Expected failure")
            } catch let failure as ControlError {
                #expect(failure.tag == "TaskFailed")
                #expect(failure.message == "Rejected")
                #expect(failure.data == nil)
            }
            control.registerAsyncQuery("detail", description: "Reject fetch", input: EmptyInput.self, value: Int.self) { _ in throw error }
            _ = control.readAsync("detail", input: EmptyInput(), value: Int.self)
            _ = try await control.dispatch("app.idle")
            if case .failure(let failure, _) = control.readAsync("detail", input: EmptyInput(), value: Int.self).value {
                #expect(failure.tag == "TaskFailed")
                #expect(failure.data == nil)
                #expect(failure.message == "Rejected")
            } else { Issue.record("Expected failed query") }
            #expect(control.latestTask(command: "detail.fetch")?.error?.tag == "TaskFailed")
            #expect(control.latestTask(command: "detail.fetch")?.error?.data == nil)
            await control.stop()
        }
        let failure = ControlError.wrap(CancellationError())
        #expect(failure.tag == "TaskFailed")
        #expect(failure.data == nil)
    }

    @Test func cancelledBufferedLazyFetchSettlesAndCanBeRefetched() async throws {
        let control = AppControl(app: "cancel-fetch")
        var loads = 0
        control.registerAsyncQuery("detail", description: "Load once", input: EmptyInput.self, value: Int.self) { _ in loads += 1; return 42 }
        _ = control.readAsync("detail", input: EmptyInput(), value: Int.self)
        await control.stop()
        #expect(loads == 0)
        if case .failure(let error, _) = control.readAsync("detail", input: EmptyInput(), value: Int.self).value {
            #expect(error.tag == "Cancelled")
        } else { Issue.record("Cancelled fetch must not stay Loading") }
        let old = try #require(control.latestTask(command: "detail.fetch"))
        let next = control.refetch("detail", input: EmptyInput(), value: Int.self)
        #expect(next.id != old.id)
        _ = try await control.dispatch("app.idle")
        #expect(loads == 1)
        if case .success(let value) = control.readAsync("detail", input: EmptyInput(), value: Int.self).value { #expect(value == 42) }
        else { Issue.record("Expected restarted fetch success") }
        await control.stop()
    }

    @Test func contextHoldsOverlayUntilEveryRefetchSettlesWithoutStaleRevision() async throws {
        for shouldFail in [false, true] {
            let control = AppControl(app: "child-fetch", errors: ReviewFault.controlSchema)
            let state = ControlState(0)
            let first = ReviewGate(), second = ReviewGate()
            var frames: [Int] = []
            control.registerQuery("visible", description: "Record every published revision") { frames.append(state.value); return state.value }
            control.registerAsyncQuery("first", description: "Refresh authoritative state", input: EmptyInput.self, value: Int.self) { _ in
                await first.wait()
                return 1
            }
            control.registerAsyncQuery("second", description: "Refresh authoritative state", input: EmptyInput.self, value: Int.self) { _ in
                await second.wait()
                if shouldFail { throw ReviewFault(_tag: "FetchRejected", message: "Rejected", code: 1) }
                state.commit { $0 = 10 }
                return 10
            }
            let parent = control.task("write", optimistic: state.patch { $0 = 10 }) { context in
                context.refetch { control.refetch("first", input: EmptyInput(), value: Int.self) }
                context.refetch { control.refetch("second", input: EmptyInput(), value: Int.self) }
            }
            await first.waitForStart()
            await second.waitForStart()
            #expect(control.tasks.value.first { $0.id == parent.id }?.status == "done")
            #expect(state.value == 10)
            first.finish()
            while control.latestTask(command: "first.fetch")?.status == "pending" { await Task.yield() }
            #expect(state.value == 10)
            #expect(frames.dropFirst().allSatisfy { $0 == 10 })
            second.finish()
            _ = try await control.dispatch("app.idle")
            #expect(control.tasks.value.first { $0.id == parent.id }?.status == "done")
            if shouldFail {
                #expect(state.value == 0)
                if case .failure(let error, _) = control.readAsync("second", input: EmptyInput(), value: Int.self).value { #expect(error.tag == "FetchRejected") }
                else { Issue.record("Child failure belongs to the query") }
                #expect(frames.dropFirst().dropLast().allSatisfy { $0 == 10 })
            } else {
                #expect(state.value == 10)
                #expect(frames.dropFirst().allSatisfy { $0 == 10 })
            }
            await control.stop()
        }
    }

    @Test func supersedingRefetchPreservesPriorFailureWhileLoading() async throws {
        let control = AppControl(app: "prior-failure", errors: ReviewFault.controlSchema)
        let first = ReviewGate(), second = ReviewGate()
        var loads = 0
        control.registerAsyncQuery("cached", description: "Preserve the previous failure", input: EmptyInput.self, value: Int.self) { _ in
            loads += 1
            let ordinal = loads
            if ordinal == 1 { throw ReviewFault(_tag: "FetchRejected", message: "Prior failure", code: 1) }
            if ordinal == 2 { await first.wait() } else { await second.wait() }
            return ordinal
        }
        _ = control.readAsync("cached", input: EmptyInput(), value: Int.self)
        _ = try await control.dispatch("app.idle")
        _ = control.refetch("cached", input: EmptyInput(), value: Int.self)
        await first.waitForStart()
        _ = control.refetch("cached", input: EmptyInput(), value: Int.self)
        await second.waitForStart()
        if case .loading(_, let error) = control.readAsync("cached", input: EmptyInput(), value: Int.self).value {
            #expect(error?.tag == "FetchRejected")
            #expect(error?.message == "Prior failure")
        } else { Issue.record("Expected a loading retry") }
        first.finish(); second.finish()
        _ = try await control.dispatch("app.idle")
        if case .success(let value) = control.readAsync("cached", input: EmptyInput(), value: Int.self).value { #expect(value == 3) }
        else { Issue.record("Expected the latest successful result") }
        await control.stop()
    }

    @Test func stagedFetchCanPublishOptionalNilAsASuccess() async throws {
        let control = AppControl(app: "optional-fetch")
        control.registerAsyncQuery("optional", description: "An absent value is a successful result", input: EmptyInput.self, value: Int?.self) { _ in nil }
        _ = control.readAsync("optional", input: EmptyInput(), value: Int?.self)
        _ = try await control.dispatch("app.idle")
        if case .success(let value) = control.readAsync("optional", input: EmptyInput(), value: Int?.self).value { #expect(value == nil) }
        else { Issue.record("Expected an optional success, not an unstaged result") }
        await control.stop()
    }

    @Test func taskOutcomeSubscriptionSettlesAndCancellationUnsubscribes() async throws {
        let control = AppControl(app: "outcome")
        let gate = ReviewGate()
        let reference = control.task("tracked") { _ in await gate.wait() }
        await gate.waitForStart()
        let ready = AsyncStream<Void>.makeStream()
        var iterator = ready.stream.makeAsyncIterator()
        let cancelled = Task {
            ready.continuation.yield(())
            return try await control.taskOutcome(reference.id)
        }
        _ = await iterator.next()
        cancelled.cancel()
        do { _ = try await cancelled.value; Issue.record("Expected cancelled observer") }
        catch is CancellationError {}
        let observer = Task { try await control.taskOutcome(reference.id) }
        gate.finish()
        #expect(try await observer.value.status == "done")
        #expect(try await control.taskOutcome(reference.id).status == "done")
        ready.continuation.finish()
        _ = try await control.dispatch("app.idle")
        await control.stop()
    }

    @Test func failedSuccessorPreservesAcceptedPredecessorUntilLaterAcknowledgement() async throws {
        let control = AppControl(app: "failure-bound")
        let state = ControlState<[Int]>([])
        let gate = ReviewGate()
        control.registerAsyncQuery("cached", description: "Deferred truth", input: EmptyInput.self, value: Int.self) { _ in
            await gate.wait()
            return 1
        }
        control.registerCommand("save", description: "Save keyed intent", input: Int.self, output: TaskRef.self) { value in
            control.task(key: "same", optimistic: state.patch { $0.append(value) }) { context in
                if value == 1 { context.refetch { control.refetch("cached", input: EmptyInput(), value: Int.self) } }
                else if value == 2 { throw ControlError("Rejected", "Successor rejected") }
                else { context.commit { state.commit { $0.append(value) } } }
            }
        }
        _ = try control.invoke("save", input: 1, output: TaskRef.self)
        await gate.waitForStart()
        _ = try control.invoke("save", input: 2, output: TaskRef.self)
        while control.latestTask(command: "save", key: "same")?.status == "pending" { await Task.yield() }
        #expect(state.value == [1])
        _ = try control.invoke("save", input: 3, output: TaskRef.self)
        while control.latestTask(command: "save", key: "same")?.status == "pending" { await Task.yield() }
        #expect(state.value == [3])
        gate.finish()
        _ = try await control.dispatch("app.idle")
        #expect(state.value == [3])
        await control.stop()
    }

    @Test func independentUpdatesDoNotAcknowledgeTheTaskOverlay() async throws {
        let control = AppControl(app: "independent-update")
        let state = ControlState<[String]>([])
        let gate = ReviewGate()
        _ = control.task("append", optimistic: state.patch { $0.append("intent") }) { context in
            context.update { state.commit { $0.append("progress") } }
            await gate.wait()
            context.commit { state.commit { $0.append("intent") } }
        }
        await gate.waitForStart()
        #expect(state.value == ["progress", "intent"])
        #expect(state.committed == ["progress"])
        gate.finish()
        _ = try await control.dispatch("app.idle")
        #expect(state.value == ["progress", "intent"])
        #expect(state.committed == state.value)
        await control.stop()
    }

    @Test func explicitRefetchSupersedesActivationAndTransfersOwnedBarrier() async throws {
        let control = AppControl(app: "latest-fetch")
        let first = ReviewGate(), second = ReviewGate()
        var loads = 0
        var overlays: Set<UUID> = []
        let patch = OptimisticPatch(install: { overlays.insert($0) }, remove: { overlays.remove($0) })
        control.registerAsyncQuery("cached", description: "Latest fetch wins", input: EmptyInput.self, value: Int.self) { _ in
            loads += 1
            let ordinal = loads
            if ordinal == 1 { await first.wait() } else { await second.wait() }
            return ordinal
        }
        let parent = control.task("write", optimistic: patch) { context in
            context.refetch { control.refetch("cached", input: EmptyInput(), value: Int.self) }
        }
        await first.waitForStart()
        _ = control.readAsync("cached", input: EmptyInput(), value: Int.self)
        #expect(loads == 1)
        let old = try #require(control.latestTask(command: "cached.fetch"))
        let replacement = control.refetch("cached", input: EmptyInput(), value: Int.self)
        #expect(replacement.id != old.id)
        await second.waitForStart()
        #expect(control.tasks.value.first { $0.id == parent.id }?.status == "done")
        #expect(overlays.count == 1)
        first.finish()
        #expect(overlays.count == 1)
        second.finish()
        _ = try await control.dispatch("app.idle")
        #expect(overlays.isEmpty)
        if case .success(let value) = control.readAsync("cached", input: EmptyInput(), value: Int.self).value { #expect(value == 2) }
        else { Issue.record("Only the superseding fetch may publish") }
        #expect(control.tasks.value.first { $0.id == old.id }?.status == "failed")
        await control.stop()
    }

    @Test func authoritativeCommitAbsorbsOwnTransformInThePublishedRevision() async throws {
        for direct in [false, true] {
            let control = AppControl(app: "authoritative-commit")
            let state = ControlState<[String]>([])
            let gate = ReviewGate()
            var frames: [[String]] = []
            control.registerQuery("values", description: "Published values") { frames.append(state.value); return state.value }
            _ = control.task("append", optimistic: state.patch { $0.append("a") }) { context in
                if direct { state.commit { $0.append("a") } }
                else { context.commit { state.commit { $0.append("a") } } }
                await gate.wait()
            }
            await gate.waitForStart()
            #expect(frames == [[], ["a"]])
            #expect(control.read("values", as: [String].self).value == ["a"])
            #expect(control.latestTask(command: "append")?.status == "pending")
            gate.finish()
            _ = try await control.dispatch("app.idle")
            #expect(frames.dropFirst().allSatisfy { $0 == ["a"] })
            await control.stop()
        }
    }

    @Test func successorCommitBoundsEarlierRefetchOverlayLifetime() async throws {
        let control = AppControl(app: "held-flight")
        var serverValue = 0
        let state = ControlState(0)
        let gate = ReviewGate()
        control.registerAsyncQuery("cached", description: "Delayed cache refresh", input: EmptyInput.self, value: Int.self) { _ in
            await gate.wait()
            state.commit { $0 = serverValue }
            return serverValue
        }
        control.registerCommand("write", description: "Write intent", input: Int.self, output: TaskRef.self) { value in
            control.task(key: "same", optimistic: state.patch { $0 = value }) { context in
                serverValue = value
                if value == 1 { context.refetch { control.refetch("cached", input: EmptyInput(), value: Int.self) } }
                if value != 1 { state.commit { $0 = value } }
            }
        }
        let first = try control.invoke("write", input: 1, output: TaskRef.self).result
        await gate.waitForStart()
        #expect(control.latestTask(command: "write", key: "same")?.status == "done")
        let second = try control.invoke("write", input: 2, output: TaskRef.self).result
        while control.latestTask(command: "write", key: "same")?.status == "pending" { await Task.yield() }
        #expect(first != second)
        #expect(state.value == 2)
        gate.finish()
        _ = try await control.dispatch("app.idle")
        #expect(state.value == 2)
        await control.stop()
    }

    @Test func taskHistoryKeepsPendingLatestAndOnlyLastHundredSettled() async throws {
        let control = AppControl(app: "history")
        let gate = ReviewGate()
        let pending = control.task("repeat") { _ in await gate.wait() }
        await gate.waitForStart()
        let oldLatest = control.task("old") { _ in }
        _ = control.task("repeat") { _ in }
        while control.latestTask(command: "repeat")?.status == "pending" { await Task.yield() }
        var last: TaskRef?
        for _ in 0..<130 {
            last = control.task("repeat") { _ in }
            while control.latestTask(command: "repeat")?.status == "pending" { await Task.yield() }
        }
        #expect(control.tasks.value.count == 102)
        #expect(control.tasks.value.contains { $0.id == pending.id && $0.status == "pending" })
        #expect(control.tasks.value.contains { $0.id == oldLatest.id })
        #expect(control.latestTask(command: "repeat")?.id == last?.id)
        #expect(Set(control.tasks.value.map(\.id)).count == control.tasks.value.count)
        gate.finish()
        _ = try await control.dispatch("app.idle")
        #expect(control.tasks.value.count == 101)
        #expect(control.tasks.value.contains { $0.id == pending.id && $0.status == "done" })
        await control.stop()
    }

    @Test func stopRollsBackBufferedAndRunningJobsInReverseIssueOrder() async throws {
        for running in [false, true] {
            let control = AppControl(app: "reverse-stop")
            let started = AsyncStream<Int>.makeStream()
            var iterator = started.stream.makeAsyncIterator()
            var rollbacks: [Int] = []
            for id in 1...3 {
                _ = control.task("job") { _ in
                    started.continuation.yield(id)
                    try await Task.sleep(for: .seconds(3600))
                } rollback: { rollbacks.append(id) }
            }
            if running { for _ in 1...3 { _ = await iterator.next() } }
            await control.stop()
            #expect(rollbacks == [3, 2, 1])
            #expect(control.tasks.value.allSatisfy { $0.status == "failed" })
            started.continuation.finish()
        }
    }

    @Test func backgroundTransportDetachPreservesPollAndInFlightTask() async throws {
        let model = ReviewModel()
        let lifetime = ConnectionLifetime()
        let gate = ReviewGate()
        let ticks = AsyncStream<Void>.makeStream()
        var iterator = ticks.stream.makeAsyncIterator()
        _ = model.control.poll(every: .milliseconds(1)) { ticks.continuation.yield(()) }
        let work = model.control.task("write") { _ in await gate.wait() }
        await gate.waitForStart()
        lifetime.start(model)
        _ = await iterator.next()
        lifetime.stop()
        _ = await iterator.next()
        #expect(model.control.tasks.value.first { $0.id == work.id }?.status == "pending")
        lifetime.start(model)
        _ = await iterator.next()
        #expect(model.control.tasks.value.first { $0.id == work.id }?.status == "pending")
        gate.finish()
        _ = try await model.control.dispatch("app.idle")
        #expect(model.control.latestTask(command: "write")?.status == "done")
        await lifetime.close()
        ticks.continuation.finish()
    }
}
