import { readFileSync, existsSync, mkdirSync, writeFileSync, chmodSync, statSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { Schema } from 'effect'
import { wireSchemas, strict } from '../src/wire.ts'
import { makeVectors } from './vectors.mjs'

// Closed, deliberately small profile. Fail rather than silently weaken a validator.
const root = fileURLToPath(new URL('../', import.meta.url))
const swiftFlag = process.argv.indexOf('--swift-root')
if (swiftFlag < 0 || !process.argv[swiftFlag + 1]) throw new Error('Required: --swift-root /path/to/ios [--check]')
const swiftRoot = resolve(process.argv[swiftFlag + 1])
const check = process.argv.includes('--check')
const q = JSON.stringify
const docs = Object.fromEntries(Object.entries(wireSchemas).map(([name, schema]) => {
  const doc = Schema.toJsonSchemaDocument(schema, strict)
  if (Object.keys(doc.definitions).length) throw new Error('References are unsupported')
  return [name, doc.schema]
}))
const names = { Endpoint: 'PairingEndpoint' }
const named = Object.entries(docs).map(([name, schema]) => [q(schema), names[name] ?? name])
const declarations = []
const allowedByType = {
  object: ['type', 'properties', 'required', 'additionalProperties'],
  array: ['type', 'items', 'prefixItems', 'minItems', 'maxItems'],
  string: ['type', 'enum', 'pattern', 'minLength', 'maxLength'],
  integer: ['type', 'enum', 'minimum', 'maximum'],
  number: ['type', 'enum'],
}
const checks = (field, schema) => {
  const c = []
  if (schema.enum) c.push(`[${schema.enum.map(q).join(', ')}].contains(${field})`)
  if (schema.pattern) c.push(`${field}.range(of: ${q(schema.pattern)}, options: .regularExpression) != nil`)
  if (schema.minLength !== undefined) c.push(`${field}.unicodeScalars.count >= ${schema.minLength}`)
  if (schema.maxLength !== undefined) c.push(`${field}.unicodeScalars.count <= ${schema.maxLength}`)
  if (schema.minimum !== undefined) c.push(`${field} >= ${schema.minimum}`)
  if (schema.maximum !== undefined) c.push(`${field} <= ${schema.maximum}`)
  if (schema.minItems !== undefined) c.push(`${field}.count >= ${schema.minItems}`)
  if (schema.maxItems !== undefined) c.push(`${field}.count <= ${schema.maxItems}`)
  return c.length ? `    guard ${c.join(', ')} else { throw WireError.invalid }` : ''
}
const emit = (name, schema, top = false) => {
  const known = named.find(([shape]) => shape === q(schema))
  if (!top && known) return known[1]
  if (schema.anyOf || schema.oneOf) {
    if (name !== 'PairingEndpoint' || Object.keys(schema).some((k) => k !== 'anyOf' && k !== 'oneOf')) throw new Error(`Unsupported union ${name}`)
    const variants = schema.anyOf ?? schema.oneOf
    if (variants.length !== 3 || variants.some((v, i) => q(v) !== q(docs[['HttpsEndpoint', 'IrohEndpoint', 'FabricEndpoint'][i]]))) throw new Error('Unsupported endpoint union')
    const cases = [['https', 'HttpsEndpoint'], ['iroh', 'IrohEndpoint'], ['fabric', 'FabricEndpoint']]
    declarations.push(`public enum PairingEndpoint: Codable, Sendable {\n${cases.map(([key, type]) => `  case ${key}(${type})`).join('\n')}\n  public init(from decoder: Decoder) throws {\n${cases.map(([key, type]) => `    if let value = try? ${type}(from: decoder) { self = .${key}(value); return }`).join('\n')}\n    throw WireError.invalid\n  }\n  public func encode(to encoder: Encoder) throws {\n    switch self {\n${cases.map(([key]) => `    case .${key}(let value): try value.encode(to: encoder)`).join('\n')}\n    }\n  }\n}`)
    return name
  }
  const allowed = allowedByType[schema.type]
  if (!allowed || Object.keys(schema).some((key) => !allowed.includes(key))) throw new Error(`Unsupported schema ${name}: ${q(schema)}`)
  if (schema.type === 'object') {
    const fields = Object.entries(schema.properties)
    if (schema.additionalProperties !== false || fields.some(([key]) => !schema.required.includes(key)) || schema.required.length !== fields.length) throw new Error('Open/optional objects unsupported')
    if (fields.some(([key]) => !/^[a-z][A-Za-z0-9]*$/.test(key))) throw new Error('Unsupported Swift identifier')
    const types = fields.map(([key, value]) => emit(`${name}${key[0].toUpperCase()}${key.slice(1)}`, value))
    declarations.push(`public struct ${name}: Codable, Sendable {\n${fields.map(([key], i) => `  public let ${key}: ${types[i]}`).join('\n')}\n  public init(${fields.map(([key], i) => `${key}: ${types[i]}`).join(', ')}) {\n${fields.map(([key]) => `    self.${key} = ${key}`).join('\n')}\n  }\n  public init(from decoder: Decoder) throws {\n    let c = try decoder.container(keyedBy: WireKey.self)\n    guard Set(c.allKeys.map(\\.stringValue)) == Set([${fields.map(([key]) => q(key)).join(', ')}]) else { throw WireError.invalid }\n${fields.map(([key, value], i) => `    ${key} = try c.decode(${types[i]}.self, forKey: WireKey(${q(key)}))\n${checks(key, value)}`).join('\n')}\n  }\n}`)
    return name
  }
  if (schema.type === 'array') {
    if (!schema.items || schema.prefixItems?.some((item) => q(item) !== q(schema.items))) throw new Error('Non-homogeneous tuple unsupported')
    if (schema.items.type !== 'object' && !schema.items.anyOf && !schema.items.oneOf) throw new Error('Primitive array item validators unsupported')
    return `[${emit(`${name}Item`, schema.items)}]`
  }
  if (schema.type === 'string') return 'String'
  if (schema.type === 'integer') return 'Int64'
  if (schema.type === 'number' && schema.enum?.every(Number.isSafeInteger)) return 'Int64'
  throw new Error(`Unsupported number ${name}`)
}
for (const [name, schema] of Object.entries(docs)) emit(names[name] ?? name, schema, true)
const inputPaths = ['src/wire.ts', 'conformance/generate.mjs', 'conformance/vectors.mjs', 'conformance/SwiftTests.template.swift']
const hash = createHash('sha256')
for (const path of inputPaths) hash.update(path).update(readFileSync(resolve(root, path)))
hash.update('effect@4.1.0; closed-wire-profile-v1; swift-module=InfoDietListen')
const sha256 = hash.digest('hex')
const banner = `// GENERATED; DO NOT EDIT.\n// Owner: @overeng/device-pairing/conformance/generate.mjs (Effect 4.1.0)\n// Regenerate: node conformance/generate.mjs --swift-root <dotfiles>/apps/infodiet-listen/ios\n// Inputs: ${inputPaths.join(', ')}; closed-wire-profile-v1; module InfoDietListen\n// SHA256: ${sha256}\n`
const helper = `import Foundation\n\npublic enum WireError: Error { case invalid }\nstruct WireKey: CodingKey {\n  var stringValue: String\n  var intValue: Int? { nil }\n  init(_ value: String) { stringValue = value }\n  init?(stringValue: String) { self.stringValue = stringValue }\n  init?(intValue: Int) { return nil }\n}\n`
const vectors = makeVectors()
const outputs = Object.entries(docs).map(([name, schema]) => [resolve(root, `conformance/${name}.schema.json`), q({ $schema: 'https://json-schema.org/draft/2020-12/schema', ...schema }) + '\n'])
outputs.push([resolve(root, 'conformance/vectors.json'), JSON.stringify(vectors, null, 2) + '\n'])
outputs.push([resolve(swiftRoot, 'Sources/Pairing/Generated/Wire.generated.swift'), banner + helper + '\n' + declarations.join('\n\n') + '\n'])
const fixture = JSON.stringify(vectors).replaceAll('\\', '\\\\').replaceAll('"', '\\"')
outputs.push([resolve(swiftRoot, 'Tests/PairingConformanceTests.swift'), banner + readFileSync(resolve(root, 'conformance/SwiftTests.template.swift'), 'utf8').replace('__FIXTURE__', fixture)])
outputs.push([resolve(root, 'conformance/generated-manifest.json'), JSON.stringify({ generated: true, command: 'node conformance/generate.mjs --swift-root <ios>', inputs: inputPaths, toolchain: 'effect@4.1.0; closed-wire-profile-v1', sha256, outputs: ['*.schema.json', 'vectors.json', '<ios>/Sources/Pairing/Generated/Wire.generated.swift', '<ios>/Tests/PairingConformanceTests.swift'] }, null, 2) + '\n'])
for (const [path, content] of outputs) {
  const existing = existsSync(path) ? readFileSync(path, 'utf8') : undefined
  if (check) {
    if (existing !== content) throw new Error(`Generated drift: ${path}`)
    if (statSync(path).mode & 0o222) throw new Error(`Generated output is writable: ${path}`)
  } else {
    if (existing !== content) {
      mkdirSync(dirname(path), { recursive: true })
      if (existing !== undefined) chmodSync(path, 0o644)
      writeFileSync(path, content)
    }
    chmodSync(path, 0o444)
  }
}
console.log(`${check ? 'Verified' : 'Generated'} ${outputs.length} artifacts; sha256 ${sha256}`)
