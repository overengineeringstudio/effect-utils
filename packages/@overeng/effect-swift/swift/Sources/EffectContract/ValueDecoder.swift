import Foundation

/// Decodes typed models from the already validated JSON tree, without parsing bytes twice.
public func decodeValue<T: Decodable>(_ type: T.Type, from value: JSONValue) throws -> T {
    if let value = value as? T { return value }
    return try T(from: ValueDecoder(value: value))
}
private struct ValueDecoder: Decoder {
    let value: JSONValue
    var codingPath: [any CodingKey] = []
    var userInfo: [CodingUserInfoKey: Any] { [:] }
    func container<K: CodingKey>(keyedBy type: K.Type) throws -> KeyedDecodingContainer<K> {
        guard let values = value.object else { throw ContractError.invalid("expected object") }
        return KeyedDecodingContainer(ValuesKeyed<K>(values: values, codingPath: codingPath))
    }
    func unkeyedContainer() throws -> any UnkeyedDecodingContainer {
        guard case .array(let values) = value else { throw ContractError.invalid("expected array") }
        return ValuesUnkeyed(values: values, codingPath: codingPath)
    }
    func singleValueContainer() throws -> any SingleValueDecodingContainer { ValuesSingle(value: value, codingPath: codingPath) }
}
private struct ValuesKeyed<K: CodingKey>: KeyedDecodingContainerProtocol {
    let values: [String: JSONValue]
    let codingPath: [any CodingKey]
    var allKeys: [K] { values.keys.compactMap(K.init(stringValue:)) }
    func contains(_ key: K) -> Bool { values[key.stringValue] != nil }
    func decodeNil(forKey key: K) throws -> Bool { values[key.stringValue] == .null }
    func decode<T: Decodable>(_ type: T.Type, forKey key: K) throws -> T {
        guard let value = values[key.stringValue] else { throw ContractError.invalid("missing \(key.stringValue)") }
        return try decodeValue(type, from: value)
    }
    func nestedContainer<N: CodingKey>(keyedBy type: N.Type, forKey key: K) throws -> KeyedDecodingContainer<N> { try superDecoder(forKey: key).container(keyedBy: type) }
    func nestedUnkeyedContainer(forKey key: K) throws -> any UnkeyedDecodingContainer { try superDecoder(forKey: key).unkeyedContainer() }
    func superDecoder() throws -> any Decoder { ValueDecoder(value: .object(values), codingPath: codingPath) }
    func superDecoder(forKey key: K) throws -> any Decoder {
        guard let value = values[key.stringValue] else { throw ContractError.invalid("missing key") }
        return ValueDecoder(value: value, codingPath: codingPath + [key])
    }
}
private struct ValuesUnkeyed: UnkeyedDecodingContainer {
    let values: [JSONValue]
    let codingPath: [any CodingKey]
    var currentIndex = 0
    var count: Int? { values.count }
    var isAtEnd: Bool { currentIndex >= values.count }
    mutating func decodeNil() throws -> Bool {
        guard !isAtEnd else { throw ContractError.invalid("array end") }
        if values[currentIndex] == .null { currentIndex += 1; return true }
        return false
    }
    mutating func decode<T: Decodable>(_ type: T.Type) throws -> T {
        guard !isAtEnd else { throw ContractError.invalid("array end") }
        let value = try decodeValue(type, from: values[currentIndex]); currentIndex += 1; return value
    }
    mutating func superDecoder() throws -> any Decoder {
        guard !isAtEnd else { throw ContractError.invalid("array end") }
        let decoder = ValueDecoder(value: values[currentIndex], codingPath: codingPath); currentIndex += 1; return decoder
    }
    mutating func nestedContainer<N: CodingKey>(keyedBy type: N.Type) throws -> KeyedDecodingContainer<N> { try superDecoder().container(keyedBy: type) }
    mutating func nestedUnkeyedContainer() throws -> any UnkeyedDecodingContainer { try superDecoder().unkeyedContainer() }
}
private struct ValuesSingle: SingleValueDecodingContainer {
    let value: JSONValue
    let codingPath: [any CodingKey]
    func decodeNil() -> Bool { value == .null }
    func decode(_ type: Bool.Type) throws -> Bool { guard case .bool(let v) = value else { throw ContractError.invalid("bool") }; return v }
    func decode(_ type: String.Type) throws -> String { guard let v = value.string else { throw ContractError.invalid("string") }; return v }
    func decode(_ type: Double.Type) throws -> Double { guard let v = value.number, v.isFinite else { throw ContractError.invalid("number") }; return v }
    func decode(_ type: Float.Type) throws -> Float { let n = try decode(Double.self); guard abs(n) <= Double(Float.greatestFiniteMagnitude) else { throw ContractError.invalid("float overflow") }; return Float(n) }
    private func integer<T: FixedWidthInteger>(_ type: T.Type) throws -> T { let n = try decode(Double.self); guard let v = T(exactly: n) else { throw ContractError.invalid("integer") }; return v }
    func decode(_ type: Int.Type) throws -> Int { try integer(type) }
    func decode(_ type: Int8.Type) throws -> Int8 { try integer(type) }
    func decode(_ type: Int16.Type) throws -> Int16 { try integer(type) }
    func decode(_ type: Int32.Type) throws -> Int32 { try integer(type) }
    func decode(_ type: Int64.Type) throws -> Int64 { try integer(type) }
    func decode(_ type: UInt.Type) throws -> UInt { try integer(type) }
    func decode(_ type: UInt8.Type) throws -> UInt8 { try integer(type) }
    func decode(_ type: UInt16.Type) throws -> UInt16 { try integer(type) }
    func decode(_ type: UInt32.Type) throws -> UInt32 { try integer(type) }
    func decode(_ type: UInt64.Type) throws -> UInt64 { try integer(type) }
    func decode<T: Decodable>(_ type: T.Type) throws -> T { try decodeValue(type, from: value) }
}
