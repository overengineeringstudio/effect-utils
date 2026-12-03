/// One logical intent keeps this token when re-issued after failure; send it to the server's deduplication boundary.
public struct ControlTaskContext: Sendable {
    public let idempotencyKey: String
}

/// Durable task outcomes are data, including the structured domain failure.
public struct ControlTask: ControlSchemaValue {
    public let id: Int
    public let name: String
    public let key: String?
    public let idempotencyKey: String
    public internal(set) var status: String
    public internal(set) var error: ControlError?

    public static var controlSchema: JSON {
        .object(["type": .string("object"), "properties": .object([
            "id": Int.controlSchema, "name": String.controlSchema, "key": String.controlSchema,
            "idempotencyKey": String.controlSchema,
            "status": .object(["enum": .array(["pending", "done", "failed"].map(JSON.string))]),
            "error": ControlError.controlSchema
        ]), "required": .array(["id", "name", "status", "idempotencyKey"].map(JSON.string)), "additionalProperties": .bool(false)])
    }
}
