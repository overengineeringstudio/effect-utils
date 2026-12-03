import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { Schema } from 'effect'
import { describe, expect, it } from 'vitest'
import { contract, group } from '../conformance/contract.ts'
import { accepts, acceptsVector, makeVectors, type Vector } from './conformance.ts'
import { lowerDocument, emit } from './ir.ts'
import { generate } from './generate.ts'

describe('closed contract compiler', () => {
  it('enforces exact-byte generated freshness in the normal test lane', () => {
    generate(contract, {
      out: fileURLToPath(new URL('../conformance/SwiftFixture', import.meta.url)),
      runtimePath: '../../../../..', check: true,
      inputs: { 'contract.ts': readFileSync(new URL('../conformance/contract.ts', import.meta.url), 'utf8') },
    })
  })
  it('checks every committed valid and invalid golden vector', () => {
    const vectors: Vector[] = JSON.parse(readFileSync(new URL('../conformance/SwiftFixture/Tests/ConformanceTests/vectors.json', import.meta.url), 'utf8'))
    expect(vectors).toEqual(makeVectors(contract))
    for (const vector of vectors) expect(acceptsVector(contract, vector), vector.name).toBe(vector.valid)
  })
  it('agrees with the authoritative Effect JSON codec on every known valid vector', () => {
    const rpc = [...group.requests.values()][0]!
    for (const vector of makeVectors(contract)) {
      if (!vector.valid || vector.name.endsWith('future-error')) continue
      if (vector.channel === 'request') expect(() => Schema.decodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema))(vector.value)).not.toThrow()
      else {
        const envelope = vector.value as { result: { _tag: string; value?: unknown; error?: unknown } }
        const schema = envelope.result._tag === 'Success' ? rpc.successSchema : rpc.errorSchema
        expect(() => Schema.decodeUnknownSync(Schema.toCodecJson(schema))(envelope.result.value ?? envelope.result.error)).not.toThrow()
      }
    }
  })
  it('rejects unsupported keywords rather than weakening the validator', () => {
    expect(() => lowerDocument({ dialect: 'draft-2020-12', schema: { type: 'string', format: 'email' }, definitions: {} }, '')).toThrow('unsupported keyword format')
  })
  it('keeps malformed known tags invalid while tolerating genuinely new response tags', () => {
    const state = contract.states.Job!
    expect(accepts(state, { _tag: 'failed', retryable: true }, contract.definitions, true)).toBe(false)
    expect(accepts(state, { _tag: 'future', extra: true }, contract.definitions, true)).toBe(true)
    expect(accepts(state, { _tag: 'future' }, contract.definitions, false)).toBe(false)
  })
  it('composes independent emitters and rejects path collisions', () => {
    expect(emit(contract, [{ name: 'summary', emit: ir => ({ 'summary.txt': ir.name }) }])).toEqual({ 'summary.txt': 'Example' })
    expect(() => emit(contract, [{ name: 'a', emit: () => ({ a: 'a' }) }, { name: 'b', emit: () => ({ a: 'b' }) }])).toThrow('duplicate emitter output')
  })
  it('checks integer limits, Unicode code-point length, and local references', () => {
    expect(accepts({ kind: 'number', integer: true }, 9007199254740992, {})).toBe(false)
    expect(accepts({ kind: 'string', maxLength: 1 }, '😀', {})).toBe(true)
    const lowered = lowerDocument({ dialect: 'draft-2020-12', schema: { $ref: '#/$defs/Node' }, definitions: { Node: { type: 'object', properties: { next: { anyOf: [{ $ref: '#/$defs/Node' }, { type: 'null' }] } }, required: ['next'] } } }, 'Test.')
    expect(accepts(lowered.root, { next: { next: null } }, lowered.definitions)).toBe(true)
  })
})
