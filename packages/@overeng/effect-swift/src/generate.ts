import { createHash } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { emit, type ContractIR } from './ir.ts'
import { acceptsVector, makeVectors, type Vector } from './conformance.ts'
import { swiftEmitter } from './swift.ts'

/** Generate a standalone SwiftPM conformance fixture consuming the published runtime. */
export const generate = (contract: ContractIR, options: { readonly out: string; readonly runtimePath: string; readonly check: boolean; readonly inputs: Readonly<Record<string, string>>; readonly vectors?: ReadonlyArray<Vector> }): void => {
  const vectors = [...makeVectors(contract), ...(options.vectors ?? [])]
  for (const vector of vectors) if (acceptsVector(contract, vector) !== vector.valid) throw new TypeError(`invalid golden expectation: ${vector.name}`)
  const hash = createHash('sha256').update(JSON.stringify(contract)).update('effect@4.1.0;swift-codable/1').update(options.runtimePath)
  for (const name of ['ir.ts', 'swift.ts', 'conformance.ts', 'generate.ts']) hash.update(name).update(readFileSync(new URL(name, import.meta.url)))
  for (const name of ['Runtime.swift', 'ValueDecoder.swift']) hash.update(name).update(readFileSync(new URL(`../swift/Sources/EffectContract/${name}`, import.meta.url)))
  for (const [name, content] of Object.entries(options.inputs).sort(([a], [b]) => a.localeCompare(b))) hash.update(name).update(content)
  hash.update(JSON.stringify(vectors))
  const fingerprint = hash.digest('hex')
  const swift = emit(contract, [swiftEmitter])['Contract.generated.swift']!
  const cases = contract.operations.map(operation => {
    const name = `W${operation.name.replace(/[^A-Za-z0-9_]/g, '_')}`
    return `            case ${JSON.stringify(operation.name)}:\n                if vector.channel == "request" { _ = try JSONDecoder().decode(${name}.Request.self, from: bytes); let ir = try JSONDecoder().decode(JSONValue.self, from: Data(irText.utf8)); let defs = ir.object!["definitions"]!.object!; if case .array(let ops) = ir.object!["operations"]! { let op = ops.first { $0.object!["name"]!.string == vector.operation }!; try WireValidator(definitions: defs).validate(vector.value, schema: op.object!["request"]!, allowUnknown: false) } }\n                else { _ = try ${name}.decode(bytes) }`
  }).join('\n')
  const fixture = `import Foundation\nimport XCTest\nimport EffectContract\n@testable import Fixture\nprivate struct Vector: Decodable { let name: String; let operation: String; let channel: String; let valid: Bool; let value: JSONValue }\nfinal class ConformanceTests: XCTestCase {\n    func testEveryGoldenVector() throws {\n        let data = try Data(contentsOf: Bundle.module.url(forResource: "vectors", withExtension: "json")!)\n        let vectors = try JSONDecoder().decode([Vector].self, from: data)\n        let irText = ${JSON.stringify(JSON.stringify(contract))}\n        for vector in vectors {\n            let bytes = try JSONEncoder().encode(vector.value)\n            func decode() throws {\n                switch vector.operation {\n${cases}\n                default: throw ContractError.invalid("operation")\n                }\n            }\n            if vector.valid { XCTAssertNoThrow(try decode(), vector.name) }\n            else { XCTAssertThrowsError(try decode(), vector.name) }\n        }\n        print("Decoded \\(vectors.count) valid/invalid golden vectors")\n    }\n}\n`
  const outputs: Record<string, string> = {
    'Sources/Fixture/Contract.generated.swift': `// Input SHA256: ${fingerprint}\n${swift}`,
    'Tests/ConformanceTests/ConformanceTests.generated.swift': `// GENERATED; DO NOT EDIT. Input SHA256: ${fingerprint}\n${fixture}`,
    'Tests/ConformanceTests/vectors.json': JSON.stringify(vectors, null, 2) + '\n',
    'contract-ir.generated.json': JSON.stringify(contract, null, 2) + '\n',
    'Package.swift': `// swift-tools-version: 6.0\n// GENERATED; DO NOT EDIT. Input SHA256: ${fingerprint}\nimport PackageDescription\nlet package = Package(name: "Fixture", dependencies: [.package(name: "EffectContract", path: ${JSON.stringify(options.runtimePath)})], targets: [.target(name: "Fixture", dependencies: [.product(name: "EffectContract", package: "EffectContract")]), .testTarget(name: "ConformanceTests", dependencies: ["Fixture", .product(name: "EffectContract", package: "EffectContract")], resources: [.copy("vectors.json")])])\n`,
    'manifest.generated.json': JSON.stringify({ generated: true, generator: 'effect-swift-ir/1', effect: '4.1.0', sha256: fingerprint, inputs: Object.keys(options.inputs).sort(), vectors: vectors.length }, null, 2) + '\n',
  }
  for (const [relative, content] of Object.entries(outputs)) {
    const path = resolve(options.out, relative)
    const matches = existsSync(path) && readFileSync(path, 'utf8') === content
    if (options.check) {
      if (!matches) throw new TypeError(`generated drift: ${relative}`)
    } else if (!matches) {
      mkdirSync(dirname(path), { recursive: true })
      if (existsSync(path)) chmodSync(path, 0o644)
      writeFileSync(path, content)
      chmodSync(path, 0o444)
    }
  }
  console.log(`${options.check ? 'Verified' : 'Generated'} ${Object.keys(outputs).length} artifacts; ${vectors.length} vectors; sha256 ${fingerprint}`)
}
