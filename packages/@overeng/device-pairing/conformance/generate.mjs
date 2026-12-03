import { createHash } from 'node:crypto'
import { readFileSync, existsSync, mkdirSync, writeFileSync, chmodSync, statSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { Schema } from 'effect'
import { compileDocuments, compilerURL } from '@overeng/effect-swift'
import { projectSchemaDocument, projectURL } from '@overeng/effect-swift/project'

import { wireSchemas } from '../src/wire.ts'
import { makeVectors } from './vectors.mjs'

// Closed, deliberately small profile. Fail rather than silently weaken a validator.
const root = fileURLToPath(new URL('../', import.meta.url))
const swiftFlag = process.argv.indexOf('--swift-root')
if (
  swiftFlag < 0 ||
  process.argv[swiftFlag + 1] === undefined ||
  process.argv[swiftFlag + 1] === ''
)
  throw new Error('Required: --swift-root /path/to/ios [--check]')
const swiftRoot = resolve(process.argv[swiftFlag + 1])
const check = process.argv.includes('--check')
const q = JSON.stringify
const docs = Object.fromEntries(
  Object.entries(wireSchemas).map(([name, schema]) => {
    const doc = projectSchemaDocument({ Schema, schema, path: name })
    if (Object.keys(doc.definitions).length > 0) throw new Error('References are unsupported')
    return [name, doc.schema]
  }),
)
const swift = compileDocuments({ documents: docs, names: { Endpoint: 'PairingEndpoint' } })
const inputPaths = [
  'src/wire.ts',
  'conformance/generate.mjs',
  'conformance/vectors.mjs',
  'conformance/SwiftTests.template.swift',
  '@overeng/effect-swift/compiler.mjs',
  '@overeng/effect-swift/project.mjs',
]
const hash = createHash('sha256')
for (const path of inputPaths) hash.update(path).update(readFileSync(path === '@overeng/effect-swift/compiler.mjs' ? fileURLToPath(compilerURL) : path === '@overeng/effect-swift/project.mjs' ? fileURLToPath(projectURL) : resolve(root, path)))
hash.update('effect@4.1.0; closed-wire-profile-v2; swift-module=InfoDietListen')
const sha256 = hash.digest('hex')
const banner = `// GENERATED; DO NOT EDIT.\n// Owner: @overeng/device-pairing/conformance/generate.mjs (Effect 4.1.0)\n// Regenerate: node conformance/generate.mjs --swift-root <dotfiles>/apps/infodiet-listen/ios\n// Inputs: ${inputPaths.join(', ')}; closed-wire-profile-v2; module InfoDietListen\n// SHA256: ${sha256}\n`
const vectors = makeVectors()
const outputs = Object.entries(docs).map(([name, schema]) => [
  resolve(root, `conformance/${name}.schema.json`),
  q({ $schema: 'https://json-schema.org/draft/2020-12/schema', ...schema }) + '\n',
])
outputs.push([resolve(root, 'conformance/vectors.json'), JSON.stringify(vectors, null, 2) + '\n'])
outputs.push([
  resolve(swiftRoot, 'Sources/Pairing/Generated/Wire.generated.swift'),
  banner + swift,
])
const fixture = JSON.stringify(vectors).replaceAll('\\', '\\\\').replaceAll('"', '\\"')
outputs.push([
  resolve(swiftRoot, 'Tests/PairingConformanceTests.swift'),
  banner +
    readFileSync(resolve(root, 'conformance/SwiftTests.template.swift'), 'utf8').replace(
      '__FIXTURE__',
      fixture,
    ),
])
outputs.push([
  resolve(root, 'conformance/generated-manifest.json'),
  JSON.stringify(
    {
      generated: true,
      command: 'node conformance/generate.mjs --swift-root <ios>',
      inputs: inputPaths,
      toolchain: 'effect@4.1.0; closed-wire-profile-v2',
      sha256,
      outputs: [
        '*.schema.json',
        'vectors.json',
        '<ios>/Sources/Pairing/Generated/Wire.generated.swift',
        '<ios>/Tests/PairingConformanceTests.swift',
      ],
    },
    null,
    2,
  ) + '\n',
])
for (const [path, content] of outputs) {
  const existing = existsSync(path) === true ? readFileSync(path, 'utf8') : undefined
  if (check === true) {
    if (existing !== content) throw new Error(`Generated drift: ${path}`)
    if ((statSync(path).mode & 0o222) !== 0)
      throw new Error(`Generated output is writable: ${path}`)
  } else {
    if (existing !== content) {
      mkdirSync(dirname(path), { recursive: true })
      if (existing !== undefined) chmodSync(path, 0o644)
      writeFileSync(path, content)
    }
    chmodSync(path, 0o444)
  }
}
console.log(
  `${check === true ? 'Verified' : 'Generated'} ${outputs.length} artifacts; sha256 ${sha256}`,
)
