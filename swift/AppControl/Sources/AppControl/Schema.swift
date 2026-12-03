import Foundation

/// JSON exists only at the library's transport boundary, not in application models.
public enum JSON: Codable, Equatable, Sendable {
    case object([String: JSON]), array([JSON]), string(String), number(Double), bool(Bool), null

    public init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let x = try? c.decode(Bool.self) { self = .bool(x) }
        else if let x = try? c.decode(Double.self) { self = .number(x) }
        else if let x = try? c.decode(String.self) { self = .string(x) }
        else if let x = try? c.decode([String: JSON].self) { self = .object(x) }
        else { self = .array(try c.decode([JSON].self)) }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .object(let x): try c.encode(x)
        case .array(let x): try c.encode(x)
        case .string(let x): try c.encode(x)
        case .number(let x): try c.encode(x)
        case .bool(let x): try c.encode(x)
        case .null: try c.encodeNil()
        }
    }

    public subscript(_ key: String) -> JSON {
        guard case .object(let o) = self else { return .null }
        return o[key] ?? .null
    }
    public var text: String? { if case .string(let s) = self { return s }; return nil }
    public var number: Double? { if case .number(let n) = self { return n }; return nil }
    public var fields: [String: JSON]? { if case .object(let o) = self { return o }; return nil }
    public var elements: [JSON]? { if case .array(let a) = self { return a }; return nil }

    public static func encode<T: Encodable>(_ value: T) throws -> JSON {
        try JSONDecoder().decode(JSON.self, from: JSONEncoder().encode(value))
    }
    public func decode<T: Decodable>(_ type: T.Type) throws -> T {
        try JSONDecoder().decode(type, from: JSONEncoder().encode(self))
    }
    public func canonicalData() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(self)
    }
}

public protocol ControlSchemaValue: Codable, Sendable {
    static var controlSchema: JSON { get }
    static func schema(errors: JSON?) -> JSON
}
extension ControlSchemaValue {
    public static func schema(errors: JSON?) -> JSON { controlSchema }
}

public enum Schema {
    public static let draft = JSON.string("https://json-schema.org/draft/2020-12/schema")
    public static func object(_ properties: [String: JSON]) -> JSON {
        .object(["type": .string("object"), "properties": .object(properties),
                 "required": .array(properties.keys.sorted().map(JSON.string)),
                 "additionalProperties": .bool(false)])
    }
    public static func enumeration(_ values: [String]) -> JSON {
        .object(["type": .string("string"), "enum": .array(values.map(JSON.string))])
    }
    public static func document(_ schema: JSON) -> JSON {
        var object = schema.fields ?? [:]
        object["$schema"] = draft
        return .object(object)
    }
    public static func nullable(_ schema: JSON) -> JSON {
        .object(["anyOf": .array([schema, ControlUnit.controlSchema])])
    }
    public static func literal(_ value: JSON) -> JSON { .object(["const": value]) }

    /// Structural examples come from schemas, never from mutable application state.
    public static func example(_ schema: JSON) -> JSON {
        if let value = schema.fields?["const"] { return value }
        if let value = schema["enum"].elements?.first { return value }
        if let first = schema["anyOf"].elements?.first { return example(first) }
        switch schema["type"].text {
        case "object": return .object((schema["properties"].fields ?? [:]).mapValues(example))
        case "array": return .array([])
        case "string": return .string(String(repeating: "x", count: max(1, Int(schema["minLength"].number ?? 0))))
        case "integer", "number": return .number(schema["minimum"].number ?? 0)
        case "boolean": return .bool(false)
        default: return .null
        }
    }

    public static func validate(_ value: JSON, against schema: JSON) throws {
        func invalid() -> ControlError { ControlError("InvalidInput", "Value does not match the operation schema") }
        if let constant = schema.fields?["const"], constant != value { throw invalid() }
        if let choices = schema["enum"].elements, !choices.contains(value) { throw invalid() }
        if let choices = schema["anyOf"].elements {
            guard choices.contains(where: { (try? validate(value, against: $0)) != nil }) else { throw invalid() }
            return
        }
        switch schema["type"].text {
        case "object":
            guard let object = value.fields else { throw invalid() }
            let properties = schema["properties"].fields ?? [:]
            for key in schema["required"].elements ?? [] {
                guard let name = key.text, object[name] != nil else { throw invalid() }
            }
            for (key, member) in object {
                if let property = properties[key] { try validate(member, against: property) }
                else if schema["additionalProperties"] == .bool(false) { throw invalid() }
                else if let additional = schema["additionalProperties"].fields { try validate(member, against: .object(additional)) }
            }
        case "array":
            guard let array = value.elements else { throw invalid() }
            for member in array { try validate(member, against: schema["items"]) }
        case "string":
            guard let text = value.text, text.count >= Int(schema["minLength"].number ?? 0) else { throw invalid() }
        case "number", "integer":
            guard let number = value.number, number.isFinite else { throw invalid() }
            if schema["type"].text == "integer", number.rounded() != number { throw invalid() }
            if let minimum = schema["minimum"].number, number < minimum { throw invalid() }
        case "boolean": guard case .bool = value else { throw invalid() }
        case "null": guard value == .null else { throw invalid() }
        default: break
        }
    }
}

extension String: ControlSchemaValue {
    public static var controlSchema: JSON { .object(["type": .string("string")]) }
}
extension Bool: ControlSchemaValue {
    public static var controlSchema: JSON { .object(["type": .string("boolean")]) }
}
extension Int: ControlSchemaValue {
    public static var controlSchema: JSON { .object(["type": .string("integer")]) }
}
extension Double: ControlSchemaValue {
    public static var controlSchema: JSON { .object(["type": .string("number")]) }
}
extension Array: ControlSchemaValue where Element: ControlSchemaValue {
    public static var controlSchema: JSON { .object(["type": .string("array"), "items": Element.controlSchema]) }
}
extension Optional: ControlSchemaValue where Wrapped: ControlSchemaValue {
    public static var controlSchema: JSON { Schema.nullable(Wrapped.controlSchema) }
}
extension Dictionary: ControlSchemaValue where Key == String, Value: ControlSchemaValue {
    public static var controlSchema: JSON {
        .object(["type": .string("object"), "additionalProperties": Value.controlSchema])
    }
}

public struct EmptyInput: ControlSchemaValue {
    public init() {}
    public static var controlSchema: JSON { Schema.object([:]) }
}
public struct ControlUnit: ControlSchemaValue, Equatable {
    public init() {}
    public init(from decoder: any Decoder) throws {
        guard try decoder.singleValueContainer().decodeNil() else { throw ControlError("InvalidInput", "Expected null") }
    }
    public func encode(to encoder: any Encoder) throws { var c = encoder.singleValueContainer(); try c.encodeNil() }
    public static var controlSchema: JSON { .object(["type": .string("null")]) }
}
/// Typed domain errors retain their tag and schema-validated payload at the wire boundary.
public protocol ControlFailure: Error, ControlSchemaValue {
    var tag: String { get }
    var message: String { get }
}
public struct ControlError: Error, ControlSchemaValue, Equatable, CustomStringConvertible {
    public let tag: String
    public let message: String
    public let data: JSON?
    public init(_ tag: String, _ message: String, data: JSON? = nil) {
        self.tag = tag; self.message = message; self.data = data
    }
    public var description: String { "\(tag): \(message)" }
    public static var controlSchema: JSON { schema(errors: nil) }
    public static func schema(errors: JSON?) -> JSON {
        .object(["type": .string("object"),
                 "properties": .object(["tag": String.controlSchema, "message": String.controlSchema, "data": errors ?? .object([:])]),
                 "required": .array([.string("tag"), .string("message")]), "additionalProperties": .bool(false)])
    }
    static func wrap(_ failure: any Error, schema: JSON? = nil) -> ControlError {
        let message = (failure as? ControlError)?.message ?? (failure as? any ControlFailure)?.message ?? String(describing: failure)
        do {
            if let error = failure as? ControlError {
                if let schema, let data = error.data { try Schema.validate(data, against: schema) }
                return error
            }
            if let error = failure as? any ControlFailure, let schema {
                let data = try JSON.encode(error)
                try Schema.validate(data, against: type(of: error).controlSchema)
                try Schema.validate(data, against: schema)
                return ControlError(error.tag, error.message, data: data)
            }
            return ControlError("TaskFailed", message)
        } catch {
            return ControlError("TaskFailed", message)
        }
    }
}
public struct TaskRef: ControlSchemaValue, Equatable {
    public let id: Int
    public let name: String
    public static var controlSchema: JSON {
        Schema.object(["id": .object(["type": .string("integer"), "minimum": .number(1)]),
                       "name": .object(["type": .string("string"), "minLength": .number(1)])])
    }
}
public struct Snapshot<Value: ControlSchemaValue>: Sendable {
    public let value: Value
    public let revision: Int
}
public struct Receipt<Result: ControlSchemaValue>: Sendable {
    public let result: Result
    public let revision: Int
}
