import Foundation

public enum ContractError: Error { case invalid(String) }
public struct NullValue: Codable, Sendable {
    public init(from decoder: Decoder) throws {
        guard try decoder.singleValueContainer().decodeNil() else { throw ContractError.invalid("null") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encodeNil() }
}
public struct NeverValue: Codable, Sendable {
    public init(from decoder: Decoder) throws { throw ContractError.invalid("never") }
    public func encode(to encoder: Encoder) throws { throw ContractError.invalid("never") }
}
public struct WireKey: CodingKey {
    public let stringValue: String
    public var intValue: Int? { nil }
    public init(_ value: String) { stringValue = value }
    public init?(stringValue: String) { self.stringValue = stringValue }
    public init?(intValue: Int) { return nil }
}
public enum JSONValue: Codable, Sendable, Equatable {
    case null, bool(Bool), number(Double), string(String), array([JSONValue]), object([String: JSONValue])
    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) }
        else if let v = try? c.decode([JSONValue].self) { self = .array(v) }
        else { self = .object(try c.decode([String: JSONValue].self)) }
    }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .object(let v): try c.encode(v)
        }
    }
    public var object: [String: JSONValue]? { if case .object(let v) = self { v } else { nil } }
    public var string: String? { if case .string(let v) = self { v } else { nil } }
    public var number: Double? { if case .number(let v) = self { v } else { nil } }
}
public struct CorrelationID: Codable, Sendable, Equatable {
    public let value: String
    public init(_ value: String) throws {
        guard !value.isEmpty else { throw ContractError.invalid("empty correlationId") }
        self.value = value
    }
    public init(from decoder: Decoder) throws {
        value = try decoder.singleValueContainer().decode(String.self)
        guard !value.isEmpty else { throw ContractError.invalid("empty correlationId") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(value) }
}
public enum RemoteResult<TSuccess: Codable & Sendable, TFailure: Codable & Sendable>: Codable, Sendable {
    case success(TSuccess), failure(TFailure)
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        switch try c.decode(String.self, forKey: WireKey("_tag")) {
        case "Success": self = .success(try c.decode(TSuccess.self, forKey: WireKey("value")))
        case "Failure": self = .failure(try c.decode(TFailure.self, forKey: WireKey("error")))
        default: throw ContractError.invalid("unknown result tag")
        }
    }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: WireKey.self)
        switch self {
        case .success(let v): try c.encode("Success", forKey: WireKey("_tag")); try c.encode(v, forKey: WireKey("value"))
        case .failure(let e): try c.encode("Failure", forKey: WireKey("_tag")); try c.encode(e, forKey: WireKey("error"))
        }
    }
}
public struct Envelope<TSuccess: Codable & Sendable, TFailure: Codable & Sendable>: Codable, Sendable {
    public let correlationId: CorrelationID
    public let result: RemoteResult<TSuccess, TFailure>
    public init(correlationId: CorrelationID, result: RemoteResult<TSuccess, TFailure>) {
        self.correlationId = correlationId; self.result = result
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        guard try c.decode(Int.self, forKey: WireKey("version")) == 2 else { throw ContractError.invalid("unsupported envelope version") }
        correlationId = try c.decode(CorrelationID.self, forKey: WireKey("correlationId"))
        result = try c.decode(RemoteResult.self, forKey: WireKey("result"))
    }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: WireKey.self)
        try c.encode(2, forKey: WireKey("version")); try c.encode(correlationId, forKey: WireKey("correlationId")); try c.encode(result, forKey: WireKey("result"))
    }
}
/// Unknown server failures remain typed but never acquire guessed retry permission.
public struct RemoteFailure<TDetail: Codable & Sendable>: Error, Sendable {
    public let correlationId: CorrelationID
    public let detail: TDetail
    public init(correlationId: CorrelationID, detail: TDetail) { self.correlationId = correlationId; self.detail = detail }
}

/// An interpreter for the compiler's closed algebra, shared by all generated codecs.
public struct WireValidator: Sendable {
    public let definitions: [String: JSONValue]
    public init(definitions: [String: JSONValue]) { self.definitions = definitions }
    public func validate(_ value: JSONValue, schema: JSONValue, allowUnknown: Bool = true, depth: Int = 0) throws {
        guard depth < 128, let s = schema.object, let kind = s["kind"]?.string else { throw ContractError.invalid("schema or depth") }
        func check(_ ok: Bool) throws { if !ok { throw ContractError.invalid(kind) } }
        func nested(_ v: JSONValue, _ node: JSONValue) throws { try validate(v, schema: node, allowUnknown: allowUnknown, depth: depth + 1) }
        switch kind {
        case "json": break
        case "notNull": try check(value != .null)
        case "never": throw ContractError.invalid("never")
        case "null": try check(value == .null)
        case "boolean": if case .bool = value {} else { try check(false) }
        case "literal":
            if let actual = value.string, let expected = s["value"]?.string { try check(actual.utf16.elementsEqual(expected.utf16)) }
            else { try check(value == s["value"]) }
        case "ref": guard let name = s["name"]?.string, let target = definitions[name] else { throw ContractError.invalid("unresolved reference") }; try nested(value, target)
        case "string":
            guard let text = value.string else { throw ContractError.invalid("string") }
            let count = Double(text.unicodeScalars.count)
            if let min = s["minLength"]?.number { try check(count >= min) }
            if let max = s["maxLength"]?.number { try check(count <= max) }
            if let pattern = s["pattern"]?.string { try check(try NSRegularExpression(pattern: pattern).firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil) }
        case "number":
            guard let n = value.number, n.isFinite else { throw ContractError.invalid("number") }
            if s["integer"] == .bool(true) { try check(n.rounded() == n && abs(n) <= 9007199254740991) }
            if let min = s["minimum"]?.number { try check(n >= min) }
            if let max = s["maximum"]?.number { try check(n <= max) }
            if let min = s["exclusiveMinimum"]?.number { try check(n > min) }
            if let max = s["exclusiveMaximum"]?.number { try check(n < max) }
        case "array":
            guard case .array(let values) = value, let item = s["item"] else { throw ContractError.invalid("array") }
            if let min = s["minItems"]?.number { try check(Double(values.count) >= min) }
            if let max = s["maxItems"]?.number { try check(Double(values.count) <= max) }
            for v in values { try nested(v, item) }
        case "object":
            guard let values = value.object, let fields = s["fields"]?.object else { throw ContractError.invalid("object") }
            for (name, field) in fields {
                guard let f = field.object, let wire = f["wire"] else { throw ContractError.invalid("field") }
                if let v = values[name] { try nested(v, wire) } else { try check(f["optional"] == .bool(true)) }
            }
            for (name, v) in values where fields[name] == nil {
                if s["additional"] == .bool(false) { try check(false) }
                else if let extra = s["additional"], extra.object != nil { try nested(v, extra) }
            }
        case "union":
            guard case .array(let members) = s["members"] else { throw ContractError.invalid("union") }
            // Only truly new discriminators fall back. Malformed known cases must fail.
            for key in ["_tag", "kind"] {
                if let tag = value.object?[key]?.string {
                    var taggedCount = 0
                    var matching: JSONValue?
                    for member in members {
                        guard let literal = member.object?["fields"]?.object?[key]?.object?["wire"]?.object,
                              literal["kind"] == .string("literal"), let name = literal["value"]?.string else { continue }
                        taggedCount += 1
                        if name.utf16.elementsEqual(tag.utf16) { matching = member }
                    }
                    if taggedCount == members.count {
                        if let matching { try nested(value, matching); return }
                        if allowUnknown { return }
                        throw ContractError.invalid("unknown discriminator")
                    }
                }
            }
            for member in members { if (try? nested(value, member)) != nil { return } }
            throw ContractError.invalid("union")
        default: throw ContractError.invalid("unknown schema kind")
        }
    }
}
