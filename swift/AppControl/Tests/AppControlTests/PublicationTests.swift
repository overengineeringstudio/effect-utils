import Testing
@testable import AppControl

@Suite @MainActor struct PublicationTests {
    @Test func multipleChildrenPublishAppendSourcesTogetherIncludingSupersession() async throws {
        for supersede in [false, true] {
            let control = AppControl(app: "multi-child-append")
            let state = ControlState<[String]>([])
            let first = ReviewGate(), second = ReviewGate(), replacement = ReviewGate()
            var calls = 0
            control.registerAsyncQuery("first", description: "First source", input: EmptyInput.self, value: [String].self) { _ in
                calls += 1
                if calls == 1 { await first.wait() } else { await replacement.wait() }
                return ["x"]
            }
            control.registerAsyncQuery("second", description: "Second source", input: EmptyInput.self, value: [String].self) { _ in
                await second.wait()
                return ["x"]
            }
            _ = control.task("save", optimistic: state.patch { $0.append("x") }) { context in
                context.refetch { control.refetch("first", input: EmptyInput(), value: [String].self) }
                context.refetch { control.refetch("second", input: EmptyInput(), value: [String].self) }
            }
            await first.waitForStart()
            await second.waitForStart()
            control.registerQuery("visible", description: "Both projected sources") {
                let a = control.readAsync("first", input: EmptyInput(), value: [String].self).value.previous ?? []
                let b = control.readAsync("second", input: EmptyInput(), value: [String].self).value.previous ?? []
                return [a + state.value, b + state.value]
            }
            var frames: [JSON] = []
            let observation = try control.observeSnapshots(.array([.string("visible")])) { result in
                if case .success(let frame) = result { frames.append(frame["queries"].elements![0]["value"]) }
                else { Issue.record("Passive observation failed") }
            }
            frames.append(observation.initial["queries"].elements![0]["value"])
            let firstID = try #require(control.latestTask(command: "first.fetch")).id
            first.finish()
            _ = try await control.taskOutcome(firstID)
            if case .loading = control.readAsync("first", input: EmptyInput(), value: [String].self).value {} else { Issue.record("A resolved sibling must remain staged") }
            let noise = control.task("unrelated") { _ in }
            _ = try await control.taskOutcome(noise.id)
            if supersede {
                _ = control.refetch("first", input: EmptyInput(), value: [String].self)
                await replacement.waitForStart()
                let secondID = try #require(control.latestTask(command: "second.fetch")).id
                second.finish()
                _ = try await control.taskOutcome(secondID)
                #expect(state.value.isEmpty)
                if case .success = control.readAsync("second", input: EmptyInput(), value: [String].self).value {} else { Issue.record("A new epoch cannot extend an already-staged cohort") }
                if case .loading(let previous, _) = control.readAsync("first", input: EmptyInput(), value: [String].self).value { #expect(previous == ["x"]) }
                else { Issue.record("Older truth remains stale while the new epoch is pending") }
                replacement.finish()
            } else { second.finish() }
            _ = try await control.dispatch("app.idle")
            let expected: JSON = .array([.array([.string("x")]), .array([.string("x")])])
            #expect(frames.allSatisfy { $0 == expected })
            #expect(state.value.isEmpty)
            control.removeSnapshotObserver(observation.id)
            await control.stop()
        }
    }

    @Test func sharedSourceOwnersPublishAsOneCohort() async throws {
        let control = AppControl(app: "shared-child-append")
        let state = ControlState<[String: [String]]>([:])
        let a = ReviewGate(), oldB = ReviewGate(), newB = ReviewGate()
        var bCalls = 0
        control.registerAsyncQuery("a", description: "First shared source", input: EmptyInput.self, value: [String].self) { _ in
            await a.wait()
            return ["p"]
        }
        control.registerAsyncQuery("b", description: "Second shared source", input: EmptyInput.self, value: [String].self) { _ in
            bCalls += 1
            if bCalls == 1 { await oldB.wait(); return ["p"] }
            await newB.wait()
            return ["p", "q"]
        }
        _ = control.task("pair", optimistic: state.patch { $0["a", default: []].append("p"); $0["b", default: []].append("p") }) { context in
            context.refetch { control.refetch("a", input: EmptyInput(), value: [String].self) }
            context.refetch { control.refetch("b", input: EmptyInput(), value: [String].self) }
        }
        await a.waitForStart()
        await oldB.waitForStart()
        _ = control.task("single", optimistic: state.patch { $0["b", default: []].append("q") }) { context in
            context.refetch { control.refetch("b", input: EmptyInput(), value: [String].self) }
        }
        await newB.waitForStart()
        oldB.finish()
        control.registerQuery("visible", description: "Shared projected sources") {
            let left = control.readAsync("a", input: EmptyInput(), value: [String].self).value.previous ?? []
            let right = control.readAsync("b", input: EmptyInput(), value: [String].self).value.previous ?? []
            return [left + (state.value["a"] ?? []), right + (state.value["b"] ?? [])]
        }
        var frames: [JSON] = []
        let observation = try control.observeSnapshots(.array([.string("visible")])) { result in
            if case .success(let frame) = result { frames.append(frame["queries"].elements![0]["value"]) }
            else { Issue.record("Passive observation failed") }
        }
        let bID = try #require(control.latestTask(command: "b.fetch")).id
        newB.finish()
        _ = try await control.taskOutcome(bID)
        #expect(state.value["b"] == ["p", "q"])
        if case .loading = control.readAsync("b", input: EmptyInput(), value: [String].self).value {} else { Issue.record("The ready owner must wait for its overlapping cohort") }
        a.finish()
        _ = try await control.dispatch("app.idle")
        let expected: JSON = .array([.array([.string("p")]), .array([.string("p"), .string("q")])])
        #expect(frames.allSatisfy { $0 == expected })
        #expect(state.value.isEmpty)
        control.removeSnapshotObserver(observation.id)
        await control.stop()
    }

    @Test func taskResultsAndPassiveObservationHaveSeparateLifetimes() async throws {
        let control = AppControl(app: "task-results")
        let gate = ReviewGate()
        control.registerQuery("value", description: "Passive query") { 1 }
        let before = control.revision
        var frames: [JSON] = []
        let observation = try control.observeSnapshots(.array([.string("value")])) { result in
            if case .success(let frame) = result { frames.append(frame) }
        }
        #expect(control.revision == before)
        #expect(observation.initial["revision"] == .number(Double(before)))
        let task = control.task("result") { _ in await gate.wait(); return ["x"] }
        await gate.waitForStart()
        #expect(control.latestTask(command: "result")?.result == nil)
        gate.finish()
        let outcome = try await control.taskOutcome(task.id)
        #expect(outcome.result == .array([.string("x")]))
        #expect(frames.count == 1)
        control.removeSnapshotObserver(observation.id)
        let noise = control.task("noise") { _ in }
        _ = try await control.taskOutcome(noise.id)
        #expect(frames.count == 1)
        await control.stop()
    }

    @Test func stagedSourceEpochsCannotBeExtendedByLaterOwners() async throws {
        let control = AppControl(app: "ordered-epochs")
        let state = ControlState<[String]>([])
        let first = ReviewGate(), second = ReviewGate(), firstBody = ReviewGate(), secondBody = ReviewGate()
        var calls = 0
        control.registerAsyncQuery("source", description: "Ordered staged source", input: EmptyInput.self, value: [String].self) { _ in
            calls += 1
            if calls == 1 { await first.wait(); return ["a"] }
            await second.wait()
            return ["a", "b"]
        }
        let a = control.task("a", optimistic: state.patch { $0.append("a") }) { context in
            context.refetch { control.refetch("source", input: EmptyInput(), value: [String].self) }
            await firstBody.wait()
        }
        await first.waitForStart()
        await firstBody.waitForStart()
        let firstFetch = try #require(control.latestTask(command: "source.fetch"))
        first.finish()
        _ = try await control.taskOutcome(firstFetch.id)
        let b = control.task("b", optimistic: state.patch { $0.append("b") }) { context in
            context.refetch { control.refetch("source", input: EmptyInput(), value: [String].self) }
            await secondBody.wait()
        }
        await second.waitForStart()
        await secondBody.waitForStart()
        let secondFetch = try #require(control.latestTask(command: "source.fetch"))
        second.finish()
        _ = try await control.taskOutcome(secondFetch.id)
        control.registerQuery("visible", description: "Epoch projection") {
            (control.readAsync("source", input: EmptyInput(), value: [String].self).value.previous ?? []) + state.value
        }
        var frames: [JSON] = []
        let observation = try control.observeSnapshots(.array([.string("visible")])) { result in
            if case .success(let frame) = result { frames.append(frame["queries"].elements![0]["value"]) }
            else { Issue.record("Passive observation failed") }
        }
        firstBody.finish()
        _ = try await control.taskOutcome(a.id)
        #expect(state.value == ["b"])
        if case .loading(let previous, _) = control.readAsync("source", input: EmptyInput(), value: [String].self).value { #expect(previous == ["a"]) }
        else { Issue.record("The earlier epoch publishes stale truth without the later epoch") }
        secondBody.finish()
        _ = try await control.taskOutcome(b.id)
        #expect(state.value.isEmpty)
        if case .success(let value) = control.readAsync("source", input: EmptyInput(), value: [String].self).value { #expect(value == ["a", "b"]) }
        else { Issue.record("The newer epoch publishes only after its owner settles") }
        #expect(frames.allSatisfy { $0 == .array([.string("a"), .string("b")]) })
        control.removeSnapshotObserver(observation.id)
        await control.stop()
    }
}
