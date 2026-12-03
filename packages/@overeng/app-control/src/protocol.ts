import { Ajv2020 } from 'ajv/dist/2020.js'
import { Schema } from 'effect'
import type { JsonSchema } from 'effect'

/** Build identifiers advertised during instance registration. */
export const Build = Schema.Struct({ machineVersion: Schema.String, displayVersion: Schema.String })
/** JSON-RPC request envelope accepted by the control server. */
export const RpcRequest = Schema.Struct({
  jsonrpc: Schema.Literal('2.0'),
  id: Schema.Union([Schema.String, Schema.Finite]),
  method: Schema.String,
  params: Schema.optional(Schema.Unknown),
})
/** Serializable tagged application error payload. */
export const StructuredError = Schema.Struct({
  tag: Schema.String,
  message: Schema.String,
  data: Schema.optional(Schema.Unknown),
})
/** Tagged error data retained across local and wire boundaries. */
export interface StructuredError {
  tag: string
  message: string
  data?: unknown
}
/** JSON-RPC error carrying structured application details. */
export const RpcError = Schema.Struct({
  code: Schema.Finite,
  message: Schema.String,
  data: StructuredError,
})
/** Successful or failed JSON-RPC response envelope. */
export const RpcResponse = Schema.Union([
  Schema.Struct({
    jsonrpc: Schema.Literal('2.0'),
    id: Schema.Union([Schema.String, Schema.Finite, Schema.Null]),
    result: Schema.Unknown,
  }),
  Schema.Struct({
    jsonrpc: Schema.Literal('2.0'),
    id: Schema.Union([Schema.String, Schema.Finite, Schema.Null]),
    error: RpcError,
  }),
])
/** JSON-pointer predicate used by query waits. */
export const Predicate = Schema.Struct({
  pointer: Schema.String,
  op: Schema.Literals(['equals', 'gte', 'lte', 'contains', 'exists']),
  value: Schema.optional(Schema.Unknown),
})
/** Operation name and optional input for wire invocations. */
export const OpParams = Schema.Struct({
  name: Schema.String,
  input: Schema.optional(Schema.Unknown),
})
/** Query wait request with an optional timeout. */
export const WaitParams = Schema.Struct({
  query: Schema.String,
  input: Schema.optional(Schema.Unknown),
  predicate: Predicate,
  timeoutMs: Schema.optional(Schema.Finite),
})
/** Optional DOM target for screenshot capture. */
export const ScreenshotParams = Schema.Struct({ selector: Schema.optional(Schema.String) })
/** Screenshot bytes or an externally stored screenshot path. */
export const Screenshot = Schema.Union([
  Schema.Struct({ base64: Schema.String }),
  Schema.Struct({ path: Schema.String }),
])
/** Instance identity and attachment metadata registered with discovery. */
export const Registration = Schema.Struct({
  app: Schema.String,
  instanceId: Schema.String,
  build: Build,
  platform: Schema.String,
  protocolVersion: Schema.Literal(3),
  uiAttach: Schema.optional(Schema.Struct({ endpoint: Schema.String, targetId: Schema.String })),
})
/** Local discovery endpoint and authentication token. */
export const Discovery = Schema.Struct({ port: Schema.Finite, token: Schema.String })
export type Request = typeof RpcRequest.Type
export type Response = typeof RpcResponse.Type
export type Instance = typeof Registration.Type
/** Control failure with a stable tag, JSON-RPC code and optional application data. */
export class ControlError extends Error {
  tag: string
  code: number
  readonly data?: unknown
  // eslint-disable-next-line overeng/named-args -- Preserve the shared positional error constructor used across package boundaries.
  constructor(tag: string, message: string, code = -32000, data?: unknown) {
    super(message)
    this.tag = tag
    this.code = code
    if (data !== undefined) this.data = data
  }
}
/** Decode a wire value and normalize schema failures to InvalidInput. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional decoder API used by transports.
export const decode = <T>(schema: Schema.ConstraintDecoder<T>, value: unknown): T => {
  try {
    return Schema.decodeUnknownSync(schema)(value)
  } catch (error) {
    throw new ControlError('InvalidInput', String(error), -32602)
  }
}
/** Parse and validate a JSON-RPC request, distinguishing malformed JSON. */
export const parseRequest = (text: string): Request => {
  try {
    return decode(RpcRequest, JSON.parse(text))
  } catch (error) {
    if (error instanceof SyntaxError) throw new ControlError('ParseError', error.message, -32700)
    if (error instanceof ControlError)
      throw new ControlError('InvalidRequest', error.message, -32600)
    throw error
  }
}
/** Serialize a failure without discarding its tagged application data. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional response helper API.
export const failure = (id: Request['id'] | null, error: unknown): Response => {
  const tag =
    error !== null && typeof error === 'object' && 'tag' in error && typeof error.tag === 'string'
      ? error.tag
      : 'InternalError'
  const message =
    error !== null &&
    typeof error === 'object' &&
    'message' in error &&
    typeof error.message === 'string'
      ? error.message
      : String(error)
  const data =
    error !== null && typeof error === 'object' && 'data' in error ? error.data : undefined
  return {
    jsonrpc: '2.0',
    id,
    error: {
      code: error instanceof ControlError ? error.code : -32603,
      message,
      data: { tag, message, ...(data !== undefined ? { data } : {}) },
    },
  }
}
/** Extract a response result or raise its structured control error. */
export const result = (response: unknown): unknown => {
  const value = decode(RpcResponse, response)
  if ('error' in value)
    throw new ControlError(
      value.error.data.tag,
      value.error.message,
      value.error.code,
      value.error.data.data,
    )
  return value.result
}
/** JSON Schema document advertised for an operation's wire contract. */
export type JsonDocument = JsonSchema.JsonSchema
// Validate the wire schema directly: Effect's JSON Schema importer cannot represent
// all emitted constraints (notably `not`), and decoding would also strip properties.
// Draft 2020-12 formats are annotations; application-only checks remain server-owned.
const validator = new Ajv2020({ strict: false, validateFormats: false, addUsedSchema: false })
/** Validate a value against the advertised wire schema without stripping properties. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional schema validation API.
export const validateDocument = (document: JsonDocument, value: unknown): unknown => {
  try {
    const validate = validator.compile(document)
    if (validate(value) === false)
      throw new ControlError('InvalidInput', validator.errorsText(validate.errors), -32602)
    return value
  } catch (error) {
    if (error instanceof ControlError) throw error
    throw new ControlError('InvalidInput', String(error), -32602)
  }
}
/** Compare JSON-shaped values structurally rather than by object identity. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional equality API used by query caches.
export const jsonEquals = (left: unknown, right: unknown): boolean => {
  if (left === right) return true
  if (left === null || right === null || typeof left !== 'object' || typeof right !== 'object')
    return false
  if (Array.isArray(left) !== Array.isArray(right)) return false
  const keys = Object.keys(left)
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (key) =>
        Object.hasOwn(right, key) && jsonEquals(Reflect.get(left, key), Reflect.get(right, key)),
    )
  )
}
/** Evaluate a query predicate against a JSON-pointer-selected value. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional predicate API used by transports.
export const matches = (value: unknown, predicate: typeof Predicate.Type): boolean => {
  if (predicate.pointer !== '' && predicate.pointer.startsWith('/') === false)
    throw new ControlError('InvalidInput', 'JSON pointer must be empty or begin with /', -32602)
  let selected = value
  for (const key of predicate.pointer === ''
    ? []
    : predicate.pointer
        .slice(1)
        .split('/')
        .map((part) => part.replace(/~1/g, '/').replace(/~0/g, '~'))) {
    if (
      selected === null ||
      typeof selected !== 'object' ||
      Object.hasOwn(selected, key) === false
    ) {
      selected = undefined
      break
    }
    selected = Reflect.get(selected, key)
  }
  switch (predicate.op) {
    case 'exists':
      return (selected !== undefined) === (predicate.value ?? true)
    case 'equals':
      return jsonEquals(selected, predicate.value)
    case 'gte':
      return (
        typeof selected === 'number' &&
        typeof predicate.value === 'number' &&
        selected >= predicate.value
      )
    case 'lte':
      return (
        typeof selected === 'number' &&
        typeof predicate.value === 'number' &&
        selected <= predicate.value
      )
    case 'contains':
      return typeof selected === 'string' && typeof predicate.value === 'string'
        ? selected.includes(predicate.value)
        : Array.isArray(selected) && selected.some((item) => jsonEquals(item, predicate.value))
  }
}
