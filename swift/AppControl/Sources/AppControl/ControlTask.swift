import Foundation

enum ControlTaskScope {
    @TaskLocal static var overlayID: UUID? = nil
    @TaskLocal static var publishAuthoritative: (@MainActor @Sendable () -> Void)? = nil
}

/// One logical intent keeps this token when re-issued after failure; send it to the server's deduplication boundary.
public struct ControlTaskContext: Sendable {
    public let idempotencyKey: String
    let trackRefetch: @MainActor @Sendable (TaskRef) -> Void
    let commitState: @MainActor @Sendable () -> Void
    let independentState: @MainActor @Sendable () -> Void

    /// Publish authoritative state and acknowledge this task's optimistic transform in one frame.
    @MainActor public func commit(_ update: () -> Void) {
        ControlTaskScope.$publishAuthoritative.withValue(nil) { update() }
        commitState()
    }

    /// Publish independent progress without acknowledging this task's optimistic transform.
    @MainActor public func update(_ update: () -> Void) {
        ControlTaskScope.$overlayID.withValue(nil) {
            ControlTaskScope.$publishAuthoritative.withValue(nil) { update() }
        }
        independentState()
    }

    /// Keep this task's overlay until the refetch settles, without delaying its TaskRef outcome.
    @MainActor @discardableResult
    public func refetch(_ start: () -> TaskRef) -> TaskRef {
        let reference = start()
        trackRefetch(reference)
        return reference
    }
}

/// Durable task outcomes are data, including the structured domain failure.
public struct ControlTask: ControlSchemaValue {
    public let id: Int
    public let name: String
    public let key: String?
    public let idempotencyKey: String
    public internal(set) var status: String
    public internal(set) var error: ControlError?
    public internal(set) var result: JSON?
    public internal(set) var input: JSON?

    public static var controlSchema: JSON {
        .object(["type": .string("object"), "properties": .object([
            "id": Int.controlSchema, "name": String.controlSchema, "key": String.controlSchema,
            "idempotencyKey": String.controlSchema,
            "status": .object(["enum": .array(["pending", "done", "failed"].map(JSON.string))]),
            "error": ControlError.controlSchema, "result": .object([:]), "input": .object([:])
        ]), "required": .array(["id", "name", "status", "idempotencyKey"].map(JSON.string)), "additionalProperties": .bool(false)])
    }
}
