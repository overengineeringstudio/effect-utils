import Foundation

/// A failed revalidation keeps the previous successful value renderable.
public enum AsyncValue<Value: ControlSchemaValue>: ControlSchemaValue {
    case loading(previous: Value?, error: ControlError? = nil)
    case success(Value)
    case failure(ControlError, previous: Value?)

    public var previous: Value? {
        switch self {
        case .loading(let value, _), .failure(_, let value): return value
        case .success(let value): return value
        }
    }
    public var isLoading: Bool { if case .loading = self { return true }; return false }

    /// Transform only available source values while preserving loading, stale and failure.
    public func map<Output: ControlSchemaValue>(_ select: (Value) -> Output) -> AsyncValue<Output> {
        switch self {
        case .loading(let previous, let error): return .loading(previous: previous.map(select), error: error)
        case .success(let value): return .success(select(value))
        case .failure(let error, let previous): return .failure(error, previous: previous.map(select))
        }
    }

    /// Combine sources without creating caches. Failure dominates loading; selection
    /// runs only when every source has a current or retained successful value.
    public static func project<Left: ControlSchemaValue, Right: ControlSchemaValue>(
        _ left: AsyncValue<Left>, _ right: AsyncValue<Right>, select: (Left, Right) -> Value
    ) -> AsyncValue<Value> {
        let error: ControlError?
        if case .failure(let failure, _) = left { error = failure }
        else if case .failure(let failure, _) = right { error = failure }
        else { error = nil }
        let projected: Value?
        if let a = left.previous, let b = right.previous { projected = select(a, b) }
        else { projected = nil }
        if let error { return .failure(error, previous: projected) }
        if left.isLoading || right.isLoading { return .loading(previous: projected) }
        guard let projected else { preconditionFailure("Successful sources must contain values") }
        return .success(projected)
    }

    private enum CodingKeys: String, CodingKey { case _tag, stale, value, error }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let stale = try c.decode(Bool.self, forKey: .stale)
        switch try c.decode(String.self, forKey: ._tag) {
        case "Loading": self = .loading(previous: stale ? try c.decode(Value.self, forKey: .value) : nil, error: try c.decodeIfPresent(ControlError.self, forKey: .error))
        case "Success": self = .success(try c.decode(Value.self, forKey: .value))
        case "Failure": self = .failure(try c.decode(ControlError.self, forKey: .error), previous: stale ? try c.decode(Value.self, forKey: .value) : nil)
        default: throw ControlError("InvalidInput", "Unknown AsyncValue tag")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .loading(let previous, let error):
            try c.encode("Loading", forKey: ._tag)
            try c.encode(previous != nil, forKey: .stale)
            if let previous { try c.encode(previous, forKey: .value) }
            if let error { try c.encode(error, forKey: .error) }
        case .success(let value):
            try c.encode("Success", forKey: ._tag)
            try c.encode(false, forKey: .stale)
            try c.encode(value, forKey: .value)
        case .failure(let error, let previous):
            try c.encode("Failure", forKey: ._tag)
            try c.encode(previous != nil, forKey: .stale)
            try c.encode(error, forKey: .error)
            if let previous { try c.encode(previous, forKey: .value) }
        }
    }
    public static var controlSchema: JSON { schema(errors: nil) }
    public static func schema(errors errorSchema: JSON?) -> JSON {
        func branch(_ tag: String, stale: Bool, value: Bool = false, error: Bool = false) -> JSON {
            var fields: [String: JSON] = ["_tag": Schema.literal(.string(tag)), "stale": Schema.literal(.bool(stale))]
            if value { fields["value"] = Value.controlSchema }
            if error { fields["error"] = ControlError.schema(errors: errorSchema) }
            return Schema.object(fields)
        }
        return .object(["anyOf": .array([
            branch("Loading", stale: false),
            branch("Loading", stale: true, value: true),
            branch("Loading", stale: false, error: true),
            branch("Loading", stale: true, value: true, error: true),
            branch("Success", stale: false, value: true),
            branch("Failure", stale: false, error: true),
            branch("Failure", stale: true, value: true, error: true)
        ])])
    }
}
