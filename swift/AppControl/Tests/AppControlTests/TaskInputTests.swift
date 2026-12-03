import Testing
@testable import AppControl

@ControlSchema private struct TaskInputKey { let key: String }

@Suite @MainActor struct TaskInputTests {
    @Test func commandAndParameterizedFetchRecordsRetainTheirCompleteInputs() async throws {
        let control = AppControl(app: "task-inputs")
        control.registerCommand("save", description: "Track the command input", input: TaskInputKey.self, output: TaskRef.self) { [unowned control] _ in
            control.task { _ in }
        }
        control.registerAsyncQuery("source", description: "Track the fetch input", input: TaskInputKey.self, value: Int.self) { _ in 1 }
        let command = try control.invoke("save", input: TaskInputKey(key: "command"), output: TaskRef.self).result
        #expect(control.latestTask(command: "save")?.input == .object(["key": .string("command")]))
        let fetch = control.refetch("source", input: TaskInputKey(key: "fetch"), value: Int.self)
        #expect(control.latestTask(command: "source.fetch")?.input == .object(["key": .string("fetch")]))
        #expect(try await control.taskOutcome(command.id).input == .object(["key": .string("command")]))
        #expect(try await control.taskOutcome(fetch.id).input == .object(["key": .string("fetch")]))
        await control.stop()
    }
}
