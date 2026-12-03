import AppControl
import Observation
import SwiftUI

@ControlSchema struct SmokeFailure: ControlFailure {
    let _tag: String
    let message: String
    let id: String
    var tag: String { _tag }
}

@Controllable(app: "platform-smoke", errors: SmokeFailure.self)
@MainActor @Observable final class SmokeModel {
    private let state = ControlState<[String: Bool]>([:])
    /// A synchronous lookup reports absence as a value, not a thrown query error.
    @Query private func selected(id: String) -> Bool? { state.value[id] }
    /// Server-backed reads expose errors through AsyncValue.
    @Query(refetch: "refresh") private func detail(id: String) async throws(SmokeFailure) -> Bool {
        guard let value = state.committed[id] else { throw SmokeFailure(_tag: "Missing", message: "No value", id: id) }
        return value
    }
    /// Render the source's async state with the local optimistic overlay.
    @Query(project: detail) private func rendered(_ value: Bool, id: String) -> Bool { state.value[id] ?? value }
    /// This native fixture compiles context, overlay and typed-handle code on both Apple platforms.
    @Command private func set(id: String, value: Bool) -> TaskRef {
        task(key: id, optimistic: state.patch { $0[id] = value }) { context in
            // A real server call receives context.idempotencyKey; this local command commits directly.
            precondition(!context.idempotencyKey.isEmpty)
            self.state.commit { $0[id] = value }
        }
    }
}

@MainActor public struct SmokeScene: Scene {
    @State private var model = SmokeModel()
    public init() {}
    public var body: some Scene {
        WindowGroup {
            Button("Set") { _ = try? model.commands.set(id: "one", value: true) }
        }.appControl(model)
    }
}
