import { Schema } from 'effect'

import { asyncError } from './async.ts'
import {
  ControlError,
  OpParams,
  Screenshot,
  ScreenshotParams,
  WaitParams,
  decode,
  failure,
  matches,
  parseRequest,
  validateDocument,
  type Request,
  type Response,
  type JsonDocument,
} from './protocol.ts'
import { Empty, description, parse, type OpSchema } from './schema.ts'

/** Resource with an explicit, optionally asynchronous lifetime. */
export interface Disposable {
  dispose(): void | Promise<void>
}
/** Adapter that exposes a control registry to external callers. */
export interface Transport {
  expose(control: Control): Disposable | Promise<Disposable>
}
/** Application identity and optional build version overrides. */
export interface Identity {
  app: string
  build?: { id?: string; machineVersion?: string; displayVersion?: string }
}
interface Operation {
  name: string
  kind: 'query' | 'command'
  description: string
  effect: 'read' | 'write' | 'destructive'
  input: JsonDocument
  output: JsonDocument
  errors?: JsonDocument
  refetches?: string
  key?: boolean
  examples: { input: unknown }[]
  run(input: unknown): Promise<unknown>
}
/** Schemas and discovery metadata for a registered operation. */
export interface OpSpec<TInput, TOutput> {
  description?: string
  input?: OpSchema<TInput>
  output: OpSchema<TOutput>
  errors?: OpSchema
  refetches?: string
  key?: boolean
}
type Handler<TInput, TOutput> = (input: TInput) => TOutput | Promise<TOutput>
/** Serializes JSON with stable object key ordering for catalog hashing. */
export const canonical = (value: unknown): string => {
  if (Array.isArray(value) === true) return `[${value.map(canonical).join(',')}]`
  if (value !== null && typeof value === 'object')
    return `{${Object.keys(value)
      .filter((key) => Reflect.get(value, key) !== undefined)
      .toSorted()
      .map((key) => `${JSON.stringify(key)}:${canonical(Reflect.get(value, key))}`)
      .join(',')}}`
  return JSON.stringify(value) ?? 'null'
}
/** Computes the deterministic short catalog fingerprint used in machine versions. */
export const describeHash = (value: unknown): string => {
  let hash = 14695981039346656037n
  for (const byte of new TextEncoder().encode(canonical(value)))
    hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 1099511628211n)
  return hash.toString(16).padStart(16, '0').slice(0, 12)
}
const exampleInput = ({
  schema,
  root = schema,
}: {
  schema: JsonDocument
  root?: JsonDocument
}): unknown => {
  if (Array.isArray(schema.examples) === true && schema.examples.length > 0)
    return schema.examples[0]
  if ('default' in schema) return schema.default
  if (typeof schema.$ref === 'string' && schema.$ref.startsWith('#/$defs/') === true) {
    if (root.$defs === null || typeof root.$defs !== 'object')
      throw new ControlError('InvalidInput', 'Missing schema definitions', -32602)
    const referenced = Reflect.get(root.$defs, schema.$ref.slice(8))
    if (referenced === null || typeof referenced !== 'object')
      throw new ControlError('InvalidInput', 'Unresolved schema reference', -32602)
    return exampleInput({ schema: referenced, root })
  }
  if ('const' in schema) return schema.const
  if (Array.isArray(schema.enum) === true) return schema.enum[0]
  if (Array.isArray(schema.anyOf) === true)
    return exampleInput({ schema: schema.anyOf[0] as JsonDocument, root })
  if (schema.type === 'string') return 'example'
  if (schema.type === 'boolean') return true
  if (schema.type === 'null') return null
  if (schema.type === 'number' || schema.type === 'integer') {
    let minimum = -Infinity,
      maximum = Infinity
    let exclusiveMinimum = -Infinity,
      exclusiveMaximum = Infinity
    const constraints = [schema]
    while (constraints.length > 0) {
      const constraint = constraints.pop()!
      if (typeof constraint.minimum === 'number') minimum = Math.max(minimum, constraint.minimum)
      if (typeof constraint.maximum === 'number') maximum = Math.min(maximum, constraint.maximum)
      if (typeof constraint.exclusiveMinimum === 'number')
        exclusiveMinimum = Math.max(exclusiveMinimum, constraint.exclusiveMinimum)
      if (typeof constraint.exclusiveMaximum === 'number')
        exclusiveMaximum = Math.min(exclusiveMaximum, constraint.exclusiveMaximum)
      if (Array.isArray(constraint.allOf) === true)
        for (const part of constraint.allOf)
          if (part !== null && typeof part === 'object') constraints.push(part as JsonDocument)
    }
    const boundLow = Math.max(minimum, exclusiveMinimum)
    const boundHigh = Math.min(maximum, exclusiveMaximum)
    if (schema.type === 'integer') {
      const lower =
        Math.ceil(boundLow) +
        (boundLow === exclusiveMinimum && Number.isInteger(boundLow) === true ? 1 : 0)
      const upper =
        Math.floor(boundHigh) -
        (boundHigh === exclusiveMaximum && Number.isInteger(boundHigh) === true ? 1 : 0)
      return Math.min(Math.max(0, lower), upper)
    }
    if (Number.isFinite(boundLow) === true && boundLow !== exclusiveMinimum) return boundLow
    if (Number.isFinite(boundHigh) === true && boundHigh !== exclusiveMaximum) return boundHigh
    if (Number.isFinite(boundLow) === true && Number.isFinite(boundHigh) === true)
      return boundLow / 2 + boundHigh / 2
    if (Number.isFinite(boundLow) === true)
      return boundLow + Math.max(1, Math.abs(boundLow) * Number.EPSILON)
    if (Number.isFinite(boundHigh) === true)
      return boundHigh - Math.max(1, Math.abs(boundHigh) * Number.EPSILON)
    return 0
  }
  if (schema.type === 'array') return []
  if (schema.properties !== null && typeof schema.properties === 'object')
    return Object.fromEntries(
      Object.entries(schema.properties).map(([name, value]) => [
        name,
        exampleInput({ schema: value as JsonDocument, root }),
      ]),
    )
  return {}
}
/** Owns operation registration, discovery, dispatch, and bounded request logs. */
export class Control {
  readonly operations = new Map<string, Operation>()
  private readonly capabilities = new Map<string, (input: unknown) => unknown | Promise<unknown>>()
  private readonly features = new Set<string>()
  private readonly listeners = new Set<() => void>()
  private readonly logRing: {
    sequence: number
    time: string
    method: string
    name?: string
    tag?: string
  }[] = []
  private sequence = 0
  private pushSources = 0
  private readonly identityInput: Identity
  private readonly options: { warn?: (message: string) => void }
  // eslint-disable-next-line overeng/named-args -- Preserve the public identity-plus-options constructor.
  constructor(identityInput: Identity, options: { warn?: (message: string) => void } = {}) {
    this.identityInput = identityInput
    this.options = options
  }
  get identity(): { app: string; build: { machineVersion: string; displayVersion: string } } {
    const { app, build } = this.describe()
    return { app, build }
  }
  private register<TInput, TOutput>({
    kind,
    name,
    spec,
    handler,
    effect,
  }: {
    kind: Operation['kind']
    name: string
    spec: OpSpec<TInput, TOutput>
    handler: Handler<TInput, TOutput>
    effect: Operation['effect']
  }): this {
    if (this.operations.has(name) === true) throw new ControlError('DuplicateOperation', name)
    const schema = spec.input ?? Empty
    const input = schema.jsonSchema(),
      output = spec.output.jsonSchema()
    const example = exampleInput({ schema: input })
    validateDocument(input, example)
    this.operations.set(name, {
      name,
      kind,
      description: description(name, schema, spec.description, this.options.warn),
      effect,
      input,
      output,
      ...(spec.errors !== undefined ? { errors: spec.errors.jsonSchema() } : {}),
      ...(spec.refetches !== undefined ? { refetches: spec.refetches } : {}),
      ...(spec.key !== undefined ? { key: spec.key } : {}),
      examples: [{ input: example }],
      run: async (raw) => {
        const parsedInput = await parse<unknown>(schema, raw)
        let value: TOutput
        try {
          value = await handler(parsedInput as TInput)
        } catch (error) {
          if (spec.errors === undefined || error instanceof ControlError) throw error
          const structured = asyncError(error, spec.errors)
          throw new ControlError(structured.tag, structured.message, -32000, structured.data)
        }
        return parse(spec.output, value)
      },
    })
    return this
  }
  // eslint-disable-next-line overeng/named-args -- Preserve the public operation registration contract.
  query<TInput, TOutput>(
    name: string,
    spec: OpSpec<TInput, TOutput>,
    handler: Handler<TInput, TOutput>,
  ): this {
    return this.register({ kind: 'query', name, spec, handler, effect: 'read' })
  }
  // eslint-disable-next-line overeng/named-args -- Preserve the public operation registration contract.
  action<TInput, TOutput>(
    name: string,
    spec: OpSpec<TInput, TOutput> & { effect: Operation['effect'] },
    handler: Handler<TInput, TOutput>,
  ): this {
    return this.register({ kind: 'command', name, spec, handler, effect: spec.effect })
  }
  changed(): void {
    for (const listener of this.listeners) listener()
  }
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }
  observe(subscribe: (listener: () => void) => () => void): Disposable {
    const unsubscribe = subscribe(() => this.changed())
    this.pushSources++
    let disposed = false
    return {
      dispose: () => {
        if (disposed === false) {
          disposed = true
          this.pushSources--
          unsubscribe()
        }
      },
    }
  }
  feature(name: string): this {
    this.features.add(name)
    return this
  }
  // eslint-disable-next-line overeng/named-args -- Preserve the public capability name-plus-handler contract.
  capability(name: string, handler: (input: unknown) => unknown | Promise<unknown>): this {
    this.capabilities.set(name, handler)
    this.features.add(name === 'screenshot' ? 'app.screenshot' : name)
    return this
  }
  expose(transport: Transport): Disposable | Promise<Disposable> {
    return transport.expose(this)
  }
  describe() {
    const ops = [...this.operations.values()]
      .map(({ run: _run, ...op }) => op)
      .toSorted((a, b) => a.name.localeCompare(b.name))
    const displayVersion = this.identityInput.build?.displayVersion ?? this.identityInput.app
    const document = {
      app: this.identityInput.app,
      build: { displayVersion },
      protocolVersion: 3,
      ops,
      capabilities: [...this.features].toSorted(),
    }
    const injected = Reflect.get(globalThis, '__APPCTL_BUILD_ID__')
    const buildId =
      this.identityInput.build?.id ?? (typeof injected === 'string' ? injected : undefined) ?? 'dev'
    return {
      ...document,
      build: {
        displayVersion,
        machineVersion:
          this.identityInput.build?.machineVersion ?? `${buildId}-${describeHash(document)}`,
      },
    }
  }
  private async operation({
    kind,
    params,
  }: {
    kind: Operation['kind']
    params: unknown
  }): Promise<unknown> {
    const { name, input } = decode(OpParams, params)
    const op = this.operations.get(name)
    if (op === undefined || op.kind !== kind)
      throw new ControlError('UnknownOp', `${kind}: ${name}`, -32601)
    const value = await op.run(input === undefined ? {} : input)
    if (kind === 'command') this.changed()
    return value
  }
  private wait(params: unknown): Promise<unknown> {
    const options = decode(WaitParams, params)
    const timeoutMs = options.timeoutMs ?? 5000
    if (Number.isFinite(timeoutMs) === false || timeoutMs < 0 || timeoutMs > 300000)
      throw new ControlError('InvalidInput', 'timeoutMs must be between 0 and 300000', -32602)
    const { promise, resolve, reject } = Promise.withResolvers<unknown>()
    let settled = false,
      running = false,
      dirty = false
    const finish = ({ error, value }: { error?: unknown; value?: unknown } = {}) => {
      if (settled === true) return
      settled = true
      clearTimeout(deadline)
      clearInterval(poll)
      unsubscribe()
      if (Boolean(error) === true) reject(error)
      else resolve(value)
    }
    const check = async () => {
      if (settled === true) return
      if (running === true) {
        dirty = true
        return
      }
      running = true
      try {
        const value = await this.operation({
          kind: 'query',
          params: { name: options.query, input: options.input },
        })
        if (matches(Reflect.get(value as object, 'value'), options.predicate) === true)
          finish({ value })
      } catch (error) {
        finish({ error })
      } finally {
        running = false
        if (dirty === true) {
          dirty = false
          void check()
        }
      }
    }
    const unsubscribe = this.subscribe(() => {
      void check()
    })
    const deadline = setTimeout(
      () =>
        finish({ error: new ControlError('Timeout', `Condition did not match in ${timeoutMs}ms`) }),
      timeoutMs,
    )
    const poll =
      this.pushSources > 0
        ? undefined
        : setInterval(() => {
            void check()
          }, 100)
    void check()
    return promise
  }
  // eslint-disable-next-line overeng/named-args -- Preserve the public RPC method-plus-params contract.
  async call(method: string, params: unknown = {}): Promise<unknown> {
    try {
      let value: unknown
      switch (method) {
        case 'app.describe':
          value = this.describe()
          break
        case 'app.query':
          value = await this.operation({ kind: 'query', params })
          break
        case 'app.invoke':
          value = await this.operation({ kind: 'command', params })
          break
        case 'app.wait':
          value = await this.wait(params)
          break
        case 'app.screenshot': {
          const handler = this.capabilities.get('screenshot')
          if (handler === undefined)
            throw new ControlError('CapabilityUnavailable', 'No screenshot capability installed')
          value = decode(Screenshot, await handler(decode(ScreenshotParams, params)))
          break
        }
        case 'app.logs': {
          const { since } = decode(Schema.Struct({ since: Schema.optional(Schema.Finite) }), params)
          value = this.logRing.filter((entry) => entry.sequence > (since ?? 0))
          break
        }
        default:
          throw new ControlError('MethodNotFound', method, -32601)
      }
      this.record(method, undefined, params)
      return value
    } catch (error) {
      this.record(method, error instanceof ControlError ? error.tag : 'InternalError', params)
      throw error
    }
  }
  // eslint-disable-next-line overeng/named-args -- Subclasses share this protected request logging contract.
  protected record(method: string, tag?: string, params?: unknown): void {
    const name =
      params !== null &&
      typeof params === 'object' &&
      'name' in params &&
      typeof params.name === 'string'
        ? params.name
        : undefined
    this.logRing.push({
      sequence: ++this.sequence,
      time: new Date().toISOString(),
      method,
      ...(name !== undefined && name !== '' ? { name } : {}),
      ...(tag !== undefined && tag !== '' ? { tag } : {}),
    })
    if (this.logRing.length > 200) this.logRing.shift()
  }
  async handle(raw: string | Request): Promise<Response> {
    let request: Request | undefined
    try {
      request = typeof raw === 'string' ? parseRequest(raw) : parseRequest(JSON.stringify(raw))
      return {
        jsonrpc: '2.0',
        id: request.id,
        result: await this.call(request.method, request.params),
      }
    } catch (error) {
      return failure(request?.id ?? null, error)
    }
  }
}
/** Factory for an application control registry. */
export const AppControl = { make: (identity: Identity): Control => new Control(identity) }
