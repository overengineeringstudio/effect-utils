import type { ContractIR, Wire } from './ir.ts'

export interface Vector { readonly name: string; readonly operation: string; readonly channel: 'request' | 'response'; readonly valid: boolean; readonly value: unknown }
const object = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value)

/** Same closed algebra semantics as the Swift runtime; unknown response tags are preserved. */
export const accepts = (wire: Wire, value: unknown, definitions: ContractIR['definitions'], unknownTags = false, depth = 0): boolean => {
  if (depth >= 128) return false
  const next = (node: Wire, v: unknown) => accepts(node, v, definitions, unknownTags, depth + 1)
  switch (wire.kind) {
    case 'json': return value !== undefined
    case 'notNull': return value !== null && value !== undefined
    case 'never': return false
    case 'null': return value === null
    case 'boolean': return typeof value === 'boolean'
    case 'literal': return value === wire.value
    case 'ref': return definitions[wire.name] !== undefined && next(definitions[wire.name]!, value)
    case 'string': return typeof value === 'string' && (wire.minLength === undefined || [...value].length >= wire.minLength) && (wire.maxLength === undefined || [...value].length <= wire.maxLength) && (wire.pattern === undefined || new RegExp(wire.pattern).test(value))
    case 'number': return typeof value === 'number' && Number.isFinite(value) && (!wire.integer || Number.isSafeInteger(value)) && (wire.minimum === undefined || value >= wire.minimum) && (wire.maximum === undefined || value <= wire.maximum) && (wire.exclusiveMinimum === undefined || value > wire.exclusiveMinimum) && (wire.exclusiveMaximum === undefined || value < wire.exclusiveMaximum)
    case 'array': return Array.isArray(value) && (wire.minItems === undefined || value.length >= wire.minItems) && (wire.maxItems === undefined || value.length <= wire.maxItems) && value.every(v => next(wire.item, v))
    case 'object': return object(value) && Object.entries(wire.fields).every(([name, field]) => name in value ? next(field.wire, value[name]) : field.optional) && Object.entries(value).every(([name, v]) => name in wire.fields || wire.additional === true || (wire.additional !== false && next(wire.additional, v)))
    case 'union': {
      if (object(value)) for (const key of ['_tag', 'kind']) {
        const tagged = wire.members.map(member => member.kind === 'object' && member.fields[key]?.wire.kind === 'literal' ? member.fields[key].wire.value : undefined)
        if (typeof value[key] === 'string' && tagged.every(tag => typeof tag === 'string')) {
          const index = tagged.indexOf(value[key])
          return index === -1 ? unknownTags : next(wire.members[index]!, value)
        }
      }
      return wire.members.some(member => next(member, value))
    }
  }
}

export const acceptsVector = (contract: ContractIR, vector: Vector): boolean => {
  const operation = contract.operations.find(operation => operation.name === vector.operation)
  if (operation === undefined) return false
  if (vector.channel === 'request') return accepts(operation.request, vector.value, contract.definitions)
  const v = vector.value
  if (!object(v) || v.version !== 2 || typeof v.correlationId !== 'string' || v.correlationId.length === 0 || !object(v.result)) return false
  if (v.result._tag === 'Success') return accepts(operation.success, v.result.value, contract.definitions, true)
  if (v.result._tag === 'Failure') return object(v.result.error) && v.result.error.correlationId === v.correlationId && accepts(operation.error, v.result.error, contract.definitions, true)
  return false
}

/** Enumerates every union alternative, varying one field at a time to avoid a cartesian explosion. */
export const samples = (wire: Wire, definitions: ContractIR['definitions'], depth = 0): ReadonlyArray<unknown> => {
  if (depth > 12) return [null]
  const next = (node: Wire) => samples(node, definitions, depth + 1)
  switch (wire.kind) {
    case 'json': case 'notNull': return [{}]
    case 'never': return []
    case 'null': return [null]
    case 'boolean': return [true, false]
    case 'literal': return [wire.value]
    case 'ref': return next(definitions[wire.name]!)
    case 'string': {
      const candidates = ['00000000-0000-4000-8000-000000000000', 'sample', '2026-12-03T00:00:00Z', 'x'.repeat(wire.minLength ?? 1)]
      const value = candidates.find(v => accepts(wire, v, definitions))
      if (value === undefined) throw new TypeError(`Supply a supported sample for pattern ${wire.pattern}`)
      return [value]
    }
    case 'number': return [Math.max(wire.minimum ?? 0, wire.exclusiveMinimum === undefined ? 0 : Math.floor(wire.exclusiveMinimum) + 1)]
    case 'array': return next(wire.item).map(value => Array.from({ length: Math.max(1, wire.minItems ?? 0) }, () => value))
    case 'union': return wire.members.flatMap(next)
    case 'object': {
      const fields = Object.entries(wire.fields).map(([name, field]) => [name, next(field.wire)] as const)
      const base = Object.fromEntries(fields.map(([name, values]) => [name, values[0]]))
      return [base, ...fields.flatMap(([name, values]) => values.slice(1).map(value => ({ ...base, [name]: value }))) ]
    }
  }
}

export const makeVectors = (contract: ContractIR): ReadonlyArray<Vector> => {
  const vectors: Vector[] = []
  for (const op of contract.operations) {
    const envelope = (result: unknown) => ({ version: 2, correlationId: 'attempt-1', result })
    for (const [index, value] of samples(op.request, contract.definitions).entries()) vectors.push({ name: `${op.name}.request.${index}`, operation: op.name, channel: 'request', valid: true, value })
    for (const [index, value] of samples(op.success, contract.definitions).entries()) vectors.push({ name: `${op.name}.success.${index}`, operation: op.name, channel: 'response', valid: true, value: envelope({ _tag: 'Success', value }) })
    for (const [index, error] of samples(op.error, contract.definitions).entries()) vectors.push({ name: `${op.name}.failure.${index}`, operation: op.name, channel: 'response', valid: true, value: envelope({ _tag: 'Failure', error: { ...(error as object), correlationId: 'attempt-1' } }) })
    const first = vectors.find(v => v.operation === op.name && v.channel === 'response')!.value as Record<string, unknown>
    for (const [name, value] of Object.entries({ 'wrong-version': { ...first, version: 1 }, 'empty-correlation': { ...first, correlationId: '' }, 'missing-result': { version: 2, correlationId: 'attempt-1' }, 'unknown-result': envelope({ _tag: 'Future' }), 'wrong-success': envelope({ _tag: 'Success', value: false }), 'mismatched-correlation': envelope({ _tag: 'Failure', error: { _tag: 'Unauthorized', correlationId: 'other' } }) })) vectors.push({ name: `${op.name}.${name}`, operation: op.name, channel: 'response', valid: false, value })
    if (!accepts(op.request, null, contract.definitions)) vectors.push({ name: `${op.name}.invalid-request`, operation: op.name, channel: 'request', valid: false, value: null })
    vectors.push({ name: `${op.name}.future-error`, operation: op.name, channel: 'response', valid: true, value: envelope({ _tag: 'Failure', error: { _tag: 'FutureFailure', correlationId: 'attempt-1', extra: 1 } }) })
  }
  return vectors
}
