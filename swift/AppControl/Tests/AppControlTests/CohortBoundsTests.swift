import Testing
@testable import AppControl

@ControlSchema private struct CohortIntent { let key: String; let value: String }

@Suite @MainActor struct CohortBoundsTests {
    @Test func sameKeySuccessorCannotSplitAnUnreadyStagedCohort() async throws {
        for explicitCommit in [false, true] {
            let control = AppControl(app: "cohort-bound")
            let state = ControlState<[String]>([])
            let obsolete = ReviewGate(), source = ReviewGate(), coOwner = ReviewGate()
            var loads = 0
            control.registerAsyncQuery("source", description: "Shared authoritative source", input: EmptyInput.self, value: [String].self) { _ in
                loads += 1
                if loads == 1 { await obsolete.wait() } else { await source.wait() }
                return ["q", "p"]
            }
            control.registerCommand("save", description: "Share a staged cohort across keys", input: CohortIntent.self, output: TaskRef.self) { [unowned control] input in
                control.task(key: input.key, optimistic: state.patch { if input.value != "n" { $0.append(input.value) } }) { context in
                    if input.value == "n" {
                        if explicitCommit { context.commit {} }
                    } else {
                        context.refetch { control.refetch("source", input: EmptyInput(), value: [String].self) }
                        if input.value == "q" { await coOwner.wait() }
                    }
                }
            }
            let q = try control.invoke("save", input: CohortIntent(key: "q", value: "q"), output: TaskRef.self).result
            await obsolete.waitForStart()
            await coOwner.waitForStart()
            let p = try control.invoke("save", input: CohortIntent(key: "k", value: "p"), output: TaskRef.self).result
            await source.waitForStart()
            obsolete.finish()
            let fetch = try #require(control.latestTask(command: "source.fetch"))
            source.finish()
            _ = try await control.taskOutcome(fetch.id)
            _ = try await control.taskOutcome(p.id)
            control.registerQuery("visible", description: "Observe every append frame") {
                (control.readAsync("source", input: EmptyInput(), value: [String].self).value.previous ?? []) + state.value
            }
            var frames: [JSON] = []
            let observation = try control.observeSnapshots(.array([.string("visible")])) { result in
                if case .success(let frame) = result { frames.append(frame["queries"].elements![0]["value"]) }
                else { Issue.record("Passive observation failed") }
            }
            let successor = try control.invoke("save", input: CohortIntent(key: "k", value: "n"), output: TaskRef.self).result
            _ = try await control.taskOutcome(successor.id)
            #expect(state.value == ["q", "p"])
            if case .loading = control.readAsync("source", input: EmptyInput(), value: [String].self).value {} else { Issue.record("The unready co-owner still withholds authoritative truth") }
            coOwner.finish()
            _ = try await control.taskOutcome(q.id)
            #expect(state.value.isEmpty)
            #expect(frames.allSatisfy { $0 == .array([.string("q"), .string("p")]) })
            if case .success(let value) = control.readAsync("source", input: EmptyInput(), value: [String].self).value { #expect(value == ["q", "p"]) }
            else { Issue.record("The cohort must publish and release together") }
            control.removeSnapshotObserver(observation.id)
            await control.stop()
        }
    }
}
