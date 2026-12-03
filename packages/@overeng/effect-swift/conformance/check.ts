import assert from 'node:assert/strict'
import { readFileSync, mkdtempSync, chmodSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { generate } from '../src/generate.ts'
import { Schema } from 'effect'
import { contract, group } from './contract.ts'
import { accepts, acceptsVector, makeVectors, type Vector } from '../src/conformance.ts'
import { emit, lowerDocument } from '../src/ir.ts'

const vectors: Vector[] = JSON.parse(readFileSync(new URL('SwiftFixture/Tests/ConformanceTests/vectors.json', import.meta.url), 'utf8'))
assert.deepEqual(vectors, makeVectors(contract))
for (const vector of vectors) {
  assert.equal(acceptsVector(contract, vector), vector.valid, vector.name)
  if (!vector.valid || vector.name.endsWith('future-error')) continue
  const rpc = [...group.requests.values()].find(rpc => rpc._tag === vector.operation)!
  if (vector.channel === 'request') Schema.decodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema))(vector.value)
  else {
    const envelope = vector.value as { result: { _tag: string; value?: unknown; error?: unknown } }
    Schema.decodeUnknownSync(Schema.toCodecJson(envelope.result._tag === 'Success' ? rpc.successSchema : rpc.errorSchema))(envelope.result.value ?? envelope.result.error)
  }
}
assert.equal(accepts(contract.states.Job!, { _tag: 'failed', retryable: true }, contract.definitions, true), false)
assert.equal(accepts(contract.states.Job!, { _tag: 'future' }, contract.definitions, true), true)
assert.equal(accepts({ kind: 'number', integer: true }, Number.MAX_SAFE_INTEGER + 1, {}), false)
assert.equal(accepts({ kind: 'string', maxLength: 1 }, '😀', {}), true)
assert.throws(() => lowerDocument({ dialect: 'draft-2020-12', schema: { type: 'string', format: 'email' }, definitions: {} }, ''), /unsupported keyword/)
assert.deepEqual(emit(contract, [{ name: 'sample', emit: ir => ({ 'sample.txt': ir.name }) }]), { 'sample.txt': 'Example' })
const out = mkdtempSync(join(tmpdir(), 'effect-swift-conformance-'))
try {
  const options = { out, runtimePath: '../../../../..', check: false, inputs: {} }
  generate(contract, options)
  generate(contract, { ...options, check: true })
  const path = join(out, 'Sources/Fixture/Contract.generated.swift')
  chmodSync(path, 0o644)
  writeFileSync(path, '// deliberately stale golden output')
  assert.throws(() => generate(contract, { ...options, check: true }), /generated drift/)
} finally { rmSync(out, { recursive: true, force: true }) }
console.log(`PASS: ${vectors.length} golden vectors; authoritative Effect JSON codecs; closed-profile and emitter assertions`)
