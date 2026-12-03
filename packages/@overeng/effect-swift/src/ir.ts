import { Schema, type JsonSchema } from 'effect'
import type { Rpc, RpcGroup } from 'effect/rpc'

/** Closed encoded-wire algebra. Unsupported JSON Schema keywords fail compilation. */
export type Wire =
  | { readonly kind: 'json' | 'never' | 'null' | 'notNull' | 'boolean' }
  | { readonly kind: 'string'; readonly minLength?: number | undefined; readonly maxLength?: number | undefined; readonly pattern?: string | undefined }
  | { readonly kind: 'number'; readonly integer: boolean; readonly minimum?: number | undefined; readonly maximum?: number | undefined; readonly exclusiveMinimum?: number | undefined; readonly exclusiveMaximum?: number | undefined }
  | { readonly kind: 'literal'; readonly value: string | number | boolean | null }
  | { readonly kind: 'array'; readonly item: Wire; readonly minItems?: number | undefined; readonly maxItems?: number | undefined }
  | { readonly kind: 'object'; readonly fields: Readonly<Record<string, { readonly wire: Wire; readonly optional: boolean }>>; readonly additional: boolean | Wire }
  | { readonly kind: 'union'; readonly members: ReadonlyArray<Wire> }
  | { readonly kind: 'ref'; readonly name: string }

export interface ContractIR {
  readonly format: 'effect-swift-ir/1'
  readonly name: string
  readonly version: number
  readonly definitions: Readonly<Record<string, Wire>>
  readonly operations: ReadonlyArray<{ readonly name: string; readonly request: Wire; readonly success: Wire; readonly error: Wire }>
  readonly states: Readonly<Record<string, Wire>>
}
export interface Emitter { readonly name: string; readonly emit: (contract: ContractIR) => Readonly<Record<string, string>> }
type Document = JsonSchema.Document<'draft-2020-12'>
const fail = (message: string): never => { throw new TypeError(`effect-swift: ${message}`) }
const record = (value: unknown): Record<string, unknown> => {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return fail('expected schema object')
  return value as Record<string, unknown>
}
const number = (value: unknown): number | undefined => value === undefined ? undefined : typeof value === 'number' ? value : fail('expected number')
const text = (value: unknown): string | undefined => value === undefined ? undefined : typeof value === 'string' ? value : fail('expected string')
const annotations = new Set(['title', 'description', '$comment', 'default', 'examples', '$schema', '$defs'])

/** Normalizes Effect's JSON Schema document; references remain references, never recursively expanded. */
export const lowerDocument = (document: Document, prefix: string): { root: Wire; definitions: Record<string, Wire> } => {
  const definitions: Record<string, Wire> = {}
  const lower = (input: unknown): Wire => {
    if (input === true) return { kind: 'json' }
    if (input === false) return { kind: 'never' }
    const s = record(input)
    const allowed = new Set([...annotations, '$ref', 'not', 'type', 'const', 'enum', 'anyOf', 'properties', 'required', 'additionalProperties', 'items', 'minItems', 'maxItems', 'minLength', 'maxLength', 'pattern', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum'])
    for (const key of Object.keys(s)) if (!allowed.has(key)) fail(`unsupported keyword ${key}`)
    if (s.not !== undefined) {
      if (JSON.stringify(s.not) === '{"type":"null"}') return { kind: 'notNull' }
      return fail('only not-null negation is supported')
    }
    if (s.$ref !== undefined) {
      const ref = text(s.$ref)!
      if (!ref.startsWith('#/$defs/')) return fail(`external reference ${ref}`)
      return { kind: 'ref', name: prefix + ref.slice(8).replaceAll('~1', '/').replaceAll('~0', '~') }
    }
    if ('const' in s) return { kind: 'literal', value: s.const as string | number | boolean | null }
    if (Array.isArray(s.enum)) return s.enum.length === 1 ? lower({ const: s.enum[0] }) : { kind: 'union', members: s.enum.map(value => lower({ const: value })) }
    const union = s.anyOf
    if (Array.isArray(union)) return { kind: 'union', members: union.map(lower) }
    if (Array.isArray(s.type)) return { kind: 'union', members: s.type.map(type => lower({ ...s, type })) }
    switch (s.type) {
      case undefined: return Object.keys(s).every(key => annotations.has(key)) ? { kind: 'json' } : fail('missing type')
      case 'null': return { kind: 'null' }
      case 'boolean': return { kind: 'boolean' }
      case 'string': return { kind: 'string', minLength: number(s.minLength), maxLength: number(s.maxLength), pattern: text(s.pattern) }
      case 'integer': case 'number': return { kind: 'number', integer: s.type === 'integer', minimum: number(s.minimum), maximum: number(s.maximum), exclusiveMinimum: number(s.exclusiveMinimum), exclusiveMaximum: number(s.exclusiveMaximum) }
      case 'array': return { kind: 'array', item: lower(s.items ?? true), minItems: number(s.minItems), maxItems: number(s.maxItems) }
      case 'object': {
        const required = new Set(Array.isArray(s.required) ? s.required : [])
        const fields = Object.fromEntries(Object.entries(record(s.properties ?? {})).map(([key, value]) => [key, { wire: lower(value), optional: !required.has(key) }]))
        const extra = s.additionalProperties ?? true
        return { kind: 'object', fields, additional: typeof extra === 'boolean' ? extra : lower(extra) }
      }
      default: return fail(`unsupported type ${String(s.type)}`)
    }
  }
  for (const [name, schema] of Object.entries(document.definitions)) definitions[prefix + name] = lower(schema)
  return { root: lower(document.schema), definitions }
}

/** The group is authority; version and named durable states are explicit compiler inputs. */
export const fromRpcGroup = (group: RpcGroup.Any, options: { readonly name: string; readonly version: number; readonly states?: Readonly<Record<string, Schema.Top>> }): ContractIR => {
  if (options.version !== 2) fail('only negotiated envelope version 2 is supported')
  const definitions: Record<string, Wire> = {}
  const project = (schema: Schema.Top, prefix: string): Wire => {
    const result = lowerDocument(Schema.toJsonSchemaDocument(schema), prefix)
    Object.assign(definitions, result.definitions)
    return result.root
  }
  // RpcGroup.Any erases the request map; recover only the in-process library surface.
  const requestsOf = group as unknown as { readonly requests: ReadonlyMap<string, Rpc.AnyWithProps> }
  const requests = requestsOf.requests
  const operations = [...requests.values()].sort((a, b) => a.key.localeCompare(b.key)).map(rpc => ({
    name: rpc._tag,
    request: project(rpc.payloadSchema, `${rpc.key}.Request.`),
    success: project(rpc.successSchema, `${rpc.key}.Success.`),
    error: project(rpc.errorSchema, `${rpc.key}.Error.`),
  }))
  const states = Object.fromEntries(Object.entries(options.states ?? {}).map(([name, schema]) => [name, project(schema, `State.${name}.`)]))
  return { format: 'effect-swift-ir/1', name: options.name, version: options.version, definitions, operations, states }
}

export const emit = (contract: ContractIR, emitters: ReadonlyArray<Emitter>): Readonly<Record<string, string>> => {
  const outputs: Record<string, string> = {}
  for (const emitter of emitters) for (const [path, content] of Object.entries(emitter.emit(contract))) {
    if (path in outputs) fail(`duplicate emitter output ${path}`)
    outputs[path] = content
  }
  return outputs
}
