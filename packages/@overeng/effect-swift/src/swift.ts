import type { ContractIR, Emitter, Wire } from './ir.ts'

// Same Swift escaping policy as schema-codegen-swift (#2019); convergence targets that owner.
const q = (value: string | number | boolean | null): string => typeof value !== 'string' ? JSON.stringify(value) : '"' + [...value].map(character => {
  const code = character.codePointAt(0)!
  if (code >= 0xd800 && code <= 0xdfff) throw new TypeError('unpaired Unicode surrogate')
  if (character === '"' || character === '\\') return `\\${character}`
  return code < 32 || code > 126 ? `\\u{${code.toString(16)}}` : character
}).join('') + '"'
const identifier = (name: string): string => `W${name.replace(/[^A-Za-z0-9_]/g, '_')}`
const property = (name: string): string => `\`${name}\``

/** Codable models plus a transport-neutral operation codec; no HTTP/RPC runtime. */
export const swiftEmitter: Emitter = {
  name: 'swift-codable/1',
  emit: (contract: ContractIR) => {
    const declarations = new Map<string, string>()
    const usedNames = new Map<string, string>()
    const type = (wire: Wire, path: string): string => {
      const name = identifier(path)
      const old = usedNames.get(name)
      if (old !== undefined && old !== path) throw new TypeError(`Swift identifier collision: ${path} and ${old}`)
      usedNames.set(name, path)
      switch (wire.kind) {
        case 'json': case 'notNull': return 'JSONValue'
        case 'null': return 'NullValue'
        case 'never': return 'NeverValue'
        case 'boolean': return 'Bool'
        case 'string': return 'String'
        case 'number': return wire.integer ? 'Int64' : 'Double'
        case 'ref': return identifier(wire.name)
        case 'array': return `[${type(wire.item, `${path}_Element`)}]`
        case 'object': {
          if (Object.keys(wire.fields).length === 0 && wire.additional !== false) return `[String: ${typeof wire.additional === 'boolean' ? 'JSONValue' : type(wire.additional, `${path}_Value`)}]`
          if (declarations.has(name)) return name
          declarations.set(name, '')
          const fields = Object.entries(wire.fields).map(([key, field]) => {
            if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) throw new TypeError(`unsupported Swift property ${key}`)
            return `    public let ${property(key)}: ${type(field.wire, `${path}_${key}`)}${field.optional ? '?' : ''}`
          })
          const arguments_ = Object.entries(wire.fields).map(([key, field]) => `${property(key)}: ${type(field.wire, `${path}_${key}`)}${field.optional ? '? = nil' : ''}`).join(', ')
          const assignments = Object.keys(wire.fields).map(key => `        self.${property(key)} = ${property(key)}`).join('\n')
          declarations.set(name, `public struct ${name}: Codable, Sendable {\n${fields.join('\n')}\n    public init(${arguments_}) {\n${assignments}\n    }\n}`)
          return name
        }
        case 'literal': {
          const raw = typeof wire.value === 'string' ? 'String' : typeof wire.value === 'boolean' ? 'Bool' : typeof wire.value === 'number' ? 'Double' : 'JSONValue'
          const literal = wire.value === null ? '.null' : q(wire.value)
          declarations.set(name, `public struct ${name}: Codable, Sendable {\n    public init() {}\n    public init(from decoder: Decoder) throws {\n        let value = try decoder.singleValueContainer().decode(${raw}.self)\n        guard ${raw === 'String' ? `value.utf16.elementsEqual(${literal}.utf16)` : `value == ${literal}`} else { throw ContractError.invalid("literal") }\n    }\n    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(${literal}) }\n}`)
          return name
        }
        case 'union': {
          if (declarations.has(name)) return name
          declarations.set(name, '')
          const members = wire.members.map((member, index) => ({ member, swift: type(member, `${path}_Case${index}`), index }))
          const discriminator = ['_tag', 'kind'].find(key => members.every(({ member }) => member.kind === 'object' && member.fields[key]?.wire.kind === 'literal' && typeof member.fields[key].wire.value === 'string'))
          const cases = members.map(({ swift, index }) => `    case case${index}(${swift})`).join('\n')
          const decode = discriminator === undefined
            ? members.map(({ swift, index }) => `        if let value = try? ${swift}(from: decoder) { self = .case${index}(value); return }`).join('\n') + '\n        throw ContractError.invalid("union")'
            : `        let c = try decoder.container(keyedBy: WireKey.self)\n        let tag = try c.decode(String.self, forKey: WireKey(${q(discriminator)}))\n        switch tag {\n${members.map(({ member, swift, index }) => `        case let value where value.utf16.elementsEqual(${q(member.kind === 'object' && member.fields[discriminator]?.wire.kind === 'literal' ? member.fields[discriminator].wire.value : '')}.utf16): self = .case${index}(try ${swift}(from: decoder))`).join('\n')}\n        default: self = .unknown(try JSONValue(from: decoder))\n        }`
          declarations.set(name, `public indirect enum ${name}: Codable, Sendable {\n${cases}\n${discriminator === undefined ? '' : '    case unknown(JSONValue)\n'}    public init(from decoder: Decoder) throws {\n${decode}\n    }\n    public func encode(to encoder: Encoder) throws {\n        switch self {\n${members.map(({ index }) => `        case .case${index}(let value): try value.encode(to: encoder)`).join('\n')}\n${discriminator === undefined ? '' : '        case .unknown(let value): try value.encode(to: encoder)\n'}        }\n    }\n}`)
          return name
        }
      }
    }
    for (const [name, wire] of Object.entries(contract.definitions)) {
      const result = type(wire, name)
      if (result !== identifier(name)) declarations.set(identifier(name), `public typealias ${identifier(name)} = ${result}`)
    }
    for (const [name, wire] of Object.entries(contract.states)) {
      const result = type(wire, `State_${name}`)
      if (result !== identifier(`State_${name}`)) declarations.set(identifier(`State_${name}`), `public typealias ${identifier(`State_${name}`)} = ${result}`)
    }
    const operations = contract.operations.map((operation, index) => {
      const request = type(operation.request, `${operation.name}_Request`)
      const success = type(operation.success, `${operation.name}_Success`)
      const error = type(operation.error, `${operation.name}_Failure`)
      return `public enum ${identifier(operation.name)} {\n    public static let name = ${q(operation.name)}\n    public typealias Request = ${request}\n    public typealias Success = ${success}\n    public typealias Failure = ${error}\n    public static func encode(_ request: Request) throws -> Data {\n        let bytes = try JSONEncoder().encode(request)\n        let value = try JSONDecoder().decode(JSONValue.self, from: bytes)\n        try validator.validate(value, schema: operations[${index}].object!["request"]!, allowUnknown: false)\n        return bytes\n    }\n    public static func decode(_ data: Data) throws -> Envelope<Success, Failure> {\n        let value = try JSONDecoder().decode(JSONValue.self, from: data)\n        try validateEnvelope(value, operation: ${index})\n        return try decodeValue(Envelope<Success, Failure>.self, from: value)\n    }\n}`
    })
    const ir = JSON.stringify(contract).replaceAll('\\', '\\\\').replaceAll('"', '\\"')
    const source = `// GENERATED; DO NOT EDIT. effect-swift-ir/1; Effect 4.1.0\nimport Foundation\nimport EffectContract\n\nprivate let document = try! JSONDecoder().decode(JSONValue.self, from: Data("${ir}".utf8))\nprivate let validator = WireValidator(definitions: document.object!["definitions"]!.object!)\nprivate let operations: [JSONValue] = { if case .array(let values) = document.object!["operations"]! { return values }; return [] }()\nprivate func validateEnvelope(_ value: JSONValue, operation: Int) throws {\n    guard let envelope = value.object, envelope["version"] == .number(2), let correlation = envelope["correlationId"]?.string, !correlation.isEmpty, let result = envelope["result"]?.object, let tag = result["_tag"]?.string else { throw ContractError.invalid("envelope") }\n    switch tag {\n    case "Success": guard let success = result["value"] else { throw ContractError.invalid("success") }; try validator.validate(success, schema: operations[operation].object!["success"]!)\n    case "Failure": guard let failure = result["error"], failure.object?["correlationId"]?.string == correlation else { throw ContractError.invalid("failure correlation") }; try validator.validate(failure, schema: operations[operation].object!["error"]!)\n    default: throw ContractError.invalid("result tag")\n    }\n}\n\n${[...declarations.values()].join('\n\n')}\n\n${operations.join('\n\n')}\n`
    return { 'Contract.generated.swift': source }
  },
}
