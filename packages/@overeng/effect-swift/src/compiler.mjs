// Closed JSON Schema -> Swift compiler. No Effect runtime or application dependencies.
/** Include the resolved compiler source in generation fingerprints. */
export const compilerURL = import.meta.url
const q = JSON.stringify
// Same Swift-literal rules as schema-codegen-swift PR #2019; JSON quoting is not Swift quoting.
const quote = (value) => '"' + [...value].map((character) => {
  const code = character.codePointAt(0)
  if (code >= 0xd800 && code <= 0xdfff) fail('unpaired Unicode surrogate', value)
  if (character === '"' || character === '\\') return `\\${character}`
  return code < 32 || code > 126 ? `\\u{${code.toString(16)}}` : character
}).join('') + '"'
const identifier = (value) => {
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(value)) throw new Error(`Invalid Swift identifier: ${value}`)
  return `\`${value}\``
}
const title = (value) => value.replace(/[^A-Za-z0-9_]/g, '_').replace(/^./, (c) => c.toUpperCase())
const fail = (where, schema) => { throw new Error(`Unsupported closed wire profile at ${where}: ${q(schema)}`) }
export const swiftSupport = `import Foundation

public enum WireError: Error { case invalid }
struct WireKey: CodingKey {
  var stringValue: String
  var intValue: Int? { nil }
  init(_ value: String) { stringValue = value }
  init?(stringValue: String) { self.stringValue = stringValue }
  init?(intValue: Int) { return nil }
}
public struct WireNull: Codable, Sendable {
  public init(from decoder: Decoder) throws {
    guard try decoder.singleValueContainer().decodeNil() else { throw WireError.invalid }
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.singleValueContainer()
    try c.encodeNil()
  }
}
public indirect enum WireJSON: Codable, Sendable {
  case null, bool(Bool), number(Double), string(String), array([WireJSON]), object([String: WireJSON])
  public init(from decoder: Decoder) throws {
    let c = try decoder.singleValueContainer()
    if c.decodeNil() { self = .null }
    else if let v = try? c.decode(Bool.self) { self = .bool(v) }
    else if let v = try? c.decode(Double.self), v.isFinite { self = .number(v) }
    else if let v = try? c.decode(String.self) { self = .string(v) }
    else if let v = try? c.decode([WireJSON].self) { self = .array(v) }
    else { self = .object(try c.decode([String: WireJSON].self)) }
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.singleValueContainer()
    switch self {
    case .null: try c.encodeNil()
    case .bool(let v): try c.encode(v)
    case .number(let v): guard v.isFinite else { throw WireError.invalid }; try c.encode(v)
    case .string(let v): try c.encode(v)
    case .array(let v): try c.encode(v)
    case .object(let v): try c.encode(v)
    }
  }
}
`

/** Compile the explicit, closed portable wire subset; unknown keywords fail. */
export const compileDocuments = ({ documents, names = {}, unknownTags = {}, excessFields = 'reject' }) => {
  if (!['reject', 'ignore'].includes(excessFields)) throw new Error('Invalid excessFields policy')
  const declarations = []
  const named = Object.entries(documents).map(([name, doc]) => [q(doc.schema ?? doc), names[name] ?? name])
  const emitted = new Set()
  const usedUnknownTags = new Set()
  const checks = (field, schema) => {
    const c = []
    if (schema.enum) c.push(`(${schema.enum.map((v) => schema.type === 'string' ? `${field}.utf16.elementsEqual(${quote(v)}.utf16)` : `${field} == ${q(v)}`).join(' || ')})`)
    if (schema.const !== undefined) c.push(schema.type === 'string' ? `${field}.utf16.elementsEqual(${quote(schema.const)}.utf16)` : `${field} == ${q(schema.const)}`)
    if (schema.pattern) {
      if (/\(\?[imsu-]|\\[pP]\{/.test(schema.pattern)) fail('nonportable regex', schema)
      c.push(`${field}.range(of: ${quote(schema.pattern)}, options: .regularExpression) != nil`)
    }
    if (schema['x-effect-minUTF16Length'] !== undefined) c.push(`${field}.utf16.count >= ${schema['x-effect-minUTF16Length']}`)
    if (schema['x-effect-maxUTF16Length'] !== undefined) c.push(`${field}.utf16.count <= ${schema['x-effect-maxUTF16Length']}`)
    for (const [key, expr] of Object.entries({ minimum: `${field} >=`, maximum: `${field} <=`, exclusiveMinimum: `${field} >`, exclusiveMaximum: `${field} <`, minLength: `${field}.unicodeScalars.count >=`, maxLength: `${field}.unicodeScalars.count <=`, minItems: `${field}.count >=`, maxItems: `${field}.count <=` })) {
      if (schema[key] !== undefined) c.push(`${expr} ${schema[key]}`)
    }
    return c.length ? `    guard ${c.join(', ')} else { throw WireError.invalid }` : ''
  }
  const emit = (name, schema, definitions, top = false, stack = []) => {
    if (schema === true) return 'WireJSON'
    if (schema === null || typeof schema !== 'object' || Array.isArray(schema) || schema.enum?.length === 0) fail(name, schema)
    if (Object.keys(schema).length === 0) return 'WireJSON'
    if (schema.type === 'object' && Object.keys(schema).length === 1) return '[String: WireJSON]'
    const known = named.find(([shape]) => shape === q(schema))
    if (!top && known && !schema.$ref) return identifier(known[1])
    if (schema.$ref) {
      if (Object.keys(schema).length !== 1 || !schema.$ref.startsWith('#/$defs/')) fail(name, schema)
      const key = decodeURIComponent(schema.$ref.slice(8)).replaceAll('~1', '/').replaceAll('~0', '~')
      if (!definitions[key] || stack.includes(key)) fail(`recursive reference ${name}`, schema)
      return emit(name, definitions[key], definitions, top, [...stack, key])
    }
    const rawVariants = schema.anyOf ?? schema.oneOf
    // anyOf is idempotent; oneOf is not (duplicate branches change acceptance).
    let variants = schema.anyOf ? [...new Map(rawVariants.map((v) => [q(v), v])).values()] : rawVariants
    if (variants?.some((v) => v.type === 'null') && variants.filter((v) => v.type === 'object').length > 1 && variants.every((v) => v.type === 'object' || v.type === 'null')) {
      const objects = variants.filter((v) => v.type === 'object')
      variants = [{ [schema.anyOf ? 'anyOf' : 'oneOf']: objects }, { type: 'null' }]
    }
    if (variants) {
      if (Object.keys(schema).some((k) => !['anyOf', 'oneOf'].includes(k))) fail(name, schema)
      const tag = ['_tag', 'kind', 'status'].find((key) => variants.every((v) => v.type === 'object' && (v.properties?.[key]?.enum?.length === 1 || v.properties?.[key]?.const !== undefined)))
      if (!tag) {
        // Untagged finite unions are decoded in declaration order; overlapping variants fail compilation.
        const kinds = variants.map((v) => v.anyOf || v.oneOf ? 'object' : v.type)
        if (new Set(kinds).size !== kinds.length || (kinds.includes('number') && kinds.includes('integer')) || kinds.some((k) => !['string', 'integer', 'number', 'boolean', 'null', 'object', 'array'].includes(k))) fail(name, schema)
      }
      const cases = variants.map((v, i) => {
        const value = tag ? (v.properties[tag].const ?? v.properties[tag].enum[0]) : `variant${i}`
        let type = emit(`${name}${title(String(value))}`, v, definitions, false, stack)
        const validation = checks('value', v)
        if (validation) {
          const checked = identifier(`${name}${title(String(value))}Checked`)
          declarations.push(`public struct ${checked}: Codable, Sendable {\n  public let value: ${type}\n  public init(from decoder: Decoder) throws {\n    value = try ${type}(from: decoder)\n${validation}\n  }\n  public func encode(to encoder: Encoder) throws { try value.encode(to: encoder) }\n}`)
          type = checked
        }
        return { value, key: identifier(String(value).replace(/[^A-Za-z0-9_]/g, '_')), type }
      })
      if (new Set(cases.map((v) => v.value)).size !== cases.length || new Set(cases.map((v) => v.key)).size !== cases.length) fail(name, schema)
      const fallback = unknownTags[name]
      if (fallback) usedUnknownTags.add(name)
      if (fallback && (!tag || fallback !== tag)) throw new Error(`Invalid unknown tag policy: ${name}`)
      const decode = tag ? `    let c = try decoder.container(keyedBy: WireKey.self)\n    let tag = try c.decode(String.self, forKey: WireKey(${q(tag)}))\n    switch tag {\n${cases.map((v) => `    case let value where value.utf16.elementsEqual(${quote(v.value)}.utf16): self = .${v.key}(try ${v.type}(from: decoder))`).join('\n')}\n    default: ${fallback ? 'self = .unrecognized(try WireJSON(from: decoder))' : 'throw WireError.invalid'}\n    }` : `${cases.map((v) => `    if let v = try? ${v.type}(from: decoder) { self = .${v.key}(v); return }`).join('\n')}\n    throw WireError.invalid`
      declarations.push(`public indirect enum ${identifier(name)}: Codable, Sendable {\n${cases.map((v) => `  case ${v.key}(${v.type})`).join('\n')}${fallback ? '\n  case unrecognized(WireJSON)' : ''}\n  public init(from decoder: Decoder) throws {\n${decode}\n  }\n  public func encode(to encoder: Encoder) throws {\n    switch self {\n${cases.map((v) => `    case .${v.key}(let v): try v.encode(to: encoder)`).join('\n')}${fallback ? '\n    case .unrecognized(let v): try v.encode(to: encoder)' : ''}\n    }\n  }\n}`)
      return identifier(name)
    }
    const allowed = {
      object: ['type', 'properties', 'required', 'additionalProperties'],
      array: ['type', 'items', 'prefixItems', 'minItems', 'maxItems'],
      string: ['type', 'enum', 'const', 'pattern', 'minLength', 'maxLength', 'x-effect-minUTF16Length', 'x-effect-maxUTF16Length'],
      integer: ['type', 'enum', 'const', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum'],
      number: ['type', 'enum', 'const', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum'],
      boolean: ['type', 'enum', 'const'], null: ['type'],
    }[schema.type]
    if (!allowed || Object.keys(schema).some((k) => !allowed.includes(k))) fail(name, schema)
    if (schema.type === 'object') {
      if (!schema.properties && schema.additionalProperties && typeof schema.additionalProperties === 'object') return `[String: ${emit(`${name}Value`, schema.additionalProperties, definitions, false, stack)}]`
      if (schema.additionalProperties !== false) fail(name, schema)
      const fields = Object.entries(schema.properties ?? {})
      const required = schema.required ?? []
      if (required.some((key) => !fields.some(([field]) => field === key))) fail(name, schema)
      const types = fields.map(([key, value]) => emit(`${name}${title(key)}`, value, definitions, false, stack))
      const swift = fields.map(([key]) => identifier(key))
      const fieldTypes = types.map((type, i) => type + (required.includes(fields[i][0]) ? '' : '?'))
      const decode = fields.map(([key, value], i) => {
        const optional = !required.includes(key)
        const validation = checks(swift[i], value)
        const assignment = optional
          ? `    if c.contains(WireKey(${q(key)})) {\n      ${swift[i]} = try c.decode(${types[i]}.self, forKey: WireKey(${q(key)}))\n    } else {\n      ${swift[i]} = nil\n    }`
          : `    ${swift[i]} = try c.decode(${types[i]}.self, forKey: WireKey(${q(key)}))`
        return assignment + (validation ? optional ? `\n    if let ${swift[i]} {\n${validation}\n    }` : `\n${validation}` : '')
      }).join('\n')
      const knownKeys = fields.map(([key]) => `key.stringValue.utf16.elementsEqual(${quote(key)}.utf16)`).join(' || ') || 'false'
      const rejectUnknown = excessFields === 'reject' ? `    guard c.allKeys.allSatisfy({ key in ${knownKeys} }) else { throw WireError.invalid }\n` : ''
      const encode = fields.map(([key, value], i) => {
        const validation = checks(swift[i], value)
        const statement = `    try c.encode(${swift[i]}, forKey: WireKey(${q(key)}))`
        return required.includes(key)
          ? [validation, statement].filter(Boolean).join('\n')
          : `    if let ${swift[i]} {\n${[validation, statement].filter(Boolean).join('\n')}\n    }`
      }).join('\n')
      declarations.push(`public struct ${identifier(name)}: Codable, Sendable {\n${fields.map((_, i) => `  public let ${swift[i]}: ${fieldTypes[i]}`).join('\n')}\n  public init(${fields.map((_, i) => `${swift[i]}: ${fieldTypes[i]}`).join(', ')}) {\n${swift.map((key) => `    self.${key} = ${key}`).join('\n')}\n  }\n  public init(from decoder: Decoder) throws {\n    let c = try decoder.container(keyedBy: WireKey.self)\n${rejectUnknown}${decode}\n  }\n  public func encode(to encoder: Encoder) throws {\n    var c = encoder.container(keyedBy: WireKey.self)\n${encode}\n  }\n}`)
      return identifier(name)
    }
    if (schema.type === 'array') {
      if (!schema.items || schema.prefixItems?.some((item) => q(item) !== q(schema.items))) fail(name, schema)
      // Primitive item constraints need a wrapper, never silently drop them.
      const itemName = `${name}Item`
      const type = emit(itemName, schema.items, definitions, false, stack)
      const validation = checks('value', schema.items)
      if (validation) {
        const checked = identifier(`${itemName}Checked`)
        declarations.push(`public struct ${checked}: Codable, Sendable {\n  public let value: ${type}\n  public init(from decoder: Decoder) throws {\n    value = try ${type}(from: decoder)\n${validation}\n  }\n  public func encode(to encoder: Encoder) throws { try value.encode(to: encoder) }\n}`)
        return `[${checked}]`
      }
      return `[${type}]`
    }
    if (schema.type === 'number' && schema.enum?.every(Number.isSafeInteger)) return 'Int64'
    return { string: 'String', integer: 'Int64', number: 'Double', boolean: 'Bool', null: 'WireNull' }[schema.type]
  }
  for (const [key, document] of Object.entries(documents)) {
    const name = names[key] ?? key
    if (emitted.has(name)) throw new Error(`Duplicate Swift type ${name}`)
    emitted.add(name)
    const schema = document.schema ?? document
    const type = emit(name, schema, document.definitions ?? {}, true)
    if (type !== identifier(name)) {
      declarations.push(`public struct ${identifier(name)}: Codable, Sendable {\n  public let value: ${type}\n  public init(from decoder: Decoder) throws {\n    value = try ${type}(from: decoder)\n${checks('value', schema)}\n  }\n  public func encode(to encoder: Encoder) throws { try value.encode(to: encoder) }\n}`)
    }
  }
  for (const name of Object.keys(unknownTags)) if (!usedUnknownTags.has(name)) throw new Error(`Unused unknown tag policy: ${name}`)
  return swiftSupport + '\n' + declarations.join('\n\n') + '\n'
}
