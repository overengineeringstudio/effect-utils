import { ControlError, jsonEquals, type StructuredError, type JsonDocument } from './protocol.ts'
import { documentSchema, parseSync, standard, type OpSchema } from './schema.ts'

/** Structured application error retained in asynchronous query states. */
export type AsyncError = StructuredError
/** Async loading, success or failure state, optionally retaining a stale value. */
export type AsyncValue<TValue> =
  | { _tag: 'Loading'; stale: false }
  | { _tag: 'Loading'; stale: true; value: TValue; error?: AsyncError }
  | { _tag: 'Success'; stale: false; value: TValue }
  | { _tag: 'Failure'; stale: false; error: AsyncError }
  | { _tag: 'Failure'; stale: true; error: AsyncError; value: TValue }

const field = ({ value, key }: { value: unknown; key: string }): unknown => {
  try {
    return value !== null && typeof value === 'object' ? Reflect.get(value, key) : undefined
  } catch {
    return undefined
  }
}
const errorTag = (value: unknown): unknown =>
  field({ value, key: '_tag' }) ?? field({ value, key: 'tag' })

/** A declared tagged error is preserved whole in data, not reduced to its message. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional error-normalization API.
export const asyncError = (error: unknown, errors?: OpSchema): AsyncError => {
  try {
    return declaredAsyncError({ error, errors })
  } catch {
    return { tag: 'TaskFailed', message: errorMessage(error) }
  }
}
const errorMessage = (error: unknown): string => {
  const message = field({ value: error, key: 'message' })
  if (typeof message === 'string') return message
  try {
    return String(error)
  } catch {
    return 'Unknown task failure'
  }
}
const declaredAsyncError = ({
  error,
  errors,
}: {
  error: unknown
  errors: OpSchema | undefined
}): AsyncError => {
  const rawData =
    typeof field({ value: error, key: '_tag' }) === 'string'
      ? undefined
      : field({ value: error, key: 'data' })
  const data =
    errors !== undefined ? parseSync(errors, rawData === undefined ? error : rawData) : rawData
  const tag = errors !== undefined ? errorTag(data) : errorTag(error)
  const message = field({ value: error, key: 'message' }) ?? field({ value: data, key: 'message' })
  if (errors !== undefined && typeof tag !== 'string')
    throw new ControlError('InvalidInput', 'Declared errors must be tagged objects', -32602)
  if (errors !== undefined && rawData !== undefined && errorTag(error) !== tag)
    throw new ControlError('InvalidInput', 'Error tag does not match error.data', -32602)
  return {
    tag: typeof tag === 'string' ? tag : 'TaskFailed',
    message: typeof message === 'string' ? message : String(error),
    ...(data !== undefined ? { data } : {}),
  }
}

/** Relocate local references when a schema document is nested in a wire envelope. */
const nested = ({
  document,
  pointer,
}: {
  document: JsonDocument
  pointer: string
}): JsonDocument => {
  const visit = (value: unknown): unknown => {
    if (Array.isArray(value) === true) return value.map(visit)
    if (value !== null && typeof value === 'object')
      return Object.fromEntries(
        Object.entries(value).map(([key, child]) => [
          key,
          key === '$ref' && typeof child === 'string' && child.startsWith('#/') === true
            ? `#${pointer}${child.slice(1)}`
            : visit(child),
        ]),
      )
    return value
  }
  return visit(document) as JsonDocument
}

/** Wire and application validation for structured, optionally declared errors. */
export const asyncErrorSchema = (errors?: OpSchema): OpSchema<AsyncError> => {
  const declared = {
    type: 'object',
    additionalProperties: false,
    properties: {
      tag: { type: 'string' },
      message: { type: 'string' },
      data:
        errors !== undefined
          ? nested({ document: errors.jsonSchema(), pointer: '/anyOf/0/properties/data' })
          : {},
    },
    required: errors !== undefined ? ['tag', 'message', 'data'] : ['tag', 'message'],
  }
  const schema = documentSchema<AsyncError>(
    errors === undefined
      ? declared
      : {
          anyOf: [
            declared,
            {
              type: 'object',
              additionalProperties: false,
              properties: { tag: { const: 'TaskFailed' }, message: { type: 'string' } },
              required: ['tag', 'message'],
            },
          ],
        },
  )
  return standard<AsyncError>(
    {
      '~standard': {
        version: 1,
        vendor: 'appctl-errors',
        validate(value) {
          try {
            const parsed = parseSync(schema, value)
            if (parsed.tag !== 'TaskFailed' || parsed.data !== undefined)
              declaredAsyncError({ error: parsed, errors })
            return { value: parsed }
          } catch (error) {
            return { issues: [{ message: String(error) }] }
          }
        },
      },
    },
    schema.jsonSchema(),
  )
}

/** Build the complete async-state schema while retaining value and error validation. */
// eslint-disable-next-line overeng/named-args -- Preserve the public positional async-state schema API.
export const AsyncValue = <TValue>(
  value: OpSchema<TValue>,
  errors?: OpSchema,
): OpSchema<AsyncValue<TValue>> => {
  const errorSchema = asyncErrorSchema(errors)
  const variants = [
    {
      type: 'object',
      additionalProperties: false,
      properties: { _tag: { const: 'Loading' }, stale: { const: false } },
      required: ['_tag', 'stale'],
    },
    {
      type: 'object',
      additionalProperties: false,
      properties: {
        _tag: { const: 'Loading' },
        stale: { const: true },
        value: nested({ document: value.jsonSchema(), pointer: '/oneOf/1/properties/value' }),
        error: nested({ document: errorSchema.jsonSchema(), pointer: '/oneOf/1/properties/error' }),
      },
      required: ['_tag', 'stale', 'value'],
    },
    {
      type: 'object',
      additionalProperties: false,
      properties: {
        _tag: { const: 'Success' },
        stale: { const: false },
        value: nested({ document: value.jsonSchema(), pointer: '/oneOf/2/properties/value' }),
      },
      required: ['_tag', 'stale', 'value'],
    },
    {
      type: 'object',
      additionalProperties: false,
      properties: {
        _tag: { const: 'Failure' },
        stale: { const: false },
        error: nested({ document: errorSchema.jsonSchema(), pointer: '/oneOf/3/properties/error' }),
      },
      required: ['_tag', 'stale', 'error'],
    },
    {
      type: 'object',
      additionalProperties: false,
      properties: {
        _tag: { const: 'Failure' },
        stale: { const: true },
        error: nested({ document: errorSchema.jsonSchema(), pointer: '/oneOf/4/properties/error' }),
        value: nested({ document: value.jsonSchema(), pointer: '/oneOf/4/properties/value' }),
      },
      required: ['_tag', 'stale', 'error', 'value'],
    },
  ]
  const schema = documentSchema<AsyncValue<TValue>>({ oneOf: variants })
  return standard<AsyncValue<TValue>>(
    {
      '~standard': {
        version: 1,
        vendor: 'appctl-async',
        validate(raw) {
          try {
            const parsed = parseSync(schema, raw)
            if ('error' in parsed && parsed.error !== undefined)
              parseSync(errorSchema, parsed.error)
            if ('value' in parsed) parseSync(value, parsed.value)
            return { value: parsed }
          } catch (error) {
            return { issues: [{ message: String(error) }] }
          }
        },
      },
    },
    schema.jsonSchema(),
  )
}

/** Async source declaration owning input identity, loading and optional refetch command. */
export interface AsyncQuery<TInput = unknown, TValue = unknown> {
  kind: 'async'
  input: OpSchema<TInput>
  schema: OpSchema<AsyncValue<TValue>>
  valueSchema: OpSchema<TValue>
  errors?: OpSchema
  refetch?: string
  description?: string
  load(input: TInput): Promise<TValue>
}
/** Optional error contract, generated refetch name and documentation for an async source. */
export interface AsyncQueryOptions {
  refetch?: string
  errors?: OpSchema
  description?: string
}
/** Declare a cached async source and infer its generated refetch command name. */
// eslint-disable-next-line overeng/named-args -- Canonical public asyncQuery API takes positional schemas and loader.
export const asyncQuery = <TInput, TValue, const TRefetch extends string = never>(
  input: OpSchema<TInput>,
  value: OpSchema<TValue>,
  load: (input: TInput) => Promise<TValue>,
  options: Omit<AsyncQueryOptions, 'refetch'> & { refetch?: TRefetch } = {},
): AsyncQuery<TInput, TValue> & { refetch?: TRefetch } =>
  ({
    kind: 'async',
    input,
    schema: AsyncValue(value, options.errors),
    valueSchema: value,
    load,
    ...(options.errors !== undefined ? { errors: options.errors } : {}),
    ...(options.refetch !== undefined ? { refetch: options.refetch } : {}),
    ...(options.description !== undefined ? { description: options.description } : {}),
  }) as AsyncQuery<TInput, TValue> & { refetch?: TRefetch }

/** Derived async query that projects shared source values against committed app state. */
export interface ProjectedQuery<TState = unknown, TInput = unknown, TValue = unknown> {
  kind: 'projected'
  input: OpSchema<TInput>
  schema: OpSchema<AsyncValue<TValue>>
  valueSchema: OpSchema<TValue>
  errors?: OpSchema
  sources: Readonly<Record<string, AsyncQuery>>
  description?: string
  project(
    state: TState,
    sources: Record<string, AsyncValue<unknown>>,
    input: TInput,
  ): AsyncValue<TValue>
}
/** Input shared by a projected query's async sources. */
export type SourceInput<TSources extends Record<string, AsyncQuery>> =
  TSources[keyof TSources] extends AsyncQuery<infer TInput, unknown> ? TInput : never
/** Loaded source values indexed by their projection-local source names. */
export type SourceValues<TSources extends Record<string, AsyncQuery>> = {
  [TKey in keyof TSources]: TSources[TKey] extends AsyncQuery<unknown, infer TValue>
    ? TValue
    : never
}
/** Union of the loaded values contributed by a projection's sources. */
export type SourceValue<TSources extends Record<string, AsyncQuery>> =
  SourceValues<TSources>[keyof TSources]
/** Sources share an input schema. Projection never changes their cache or refetch identity. */
// eslint-disable-next-line overeng/named-args -- Canonical public projectedQuery API takes positional sources and selector.
export const projectedQuery = <TState, const TSources extends Record<string, AsyncQuery>, TValue>(
  sources: TSources,
  select: (state: TState, values: SourceValues<TSources>, input: SourceInput<TSources>) => TValue,
  options: { value?: OpSchema<TValue>; errors?: OpSchema; description?: string } = {},
): ProjectedQuery<TState, SourceInput<TSources>, TValue> => {
  const declarations = Object.values(sources)
  const first = declarations[0]
  if (first === undefined)
    throw new ControlError(
      'InvalidInput',
      'A projected query needs at least one async source',
      -32602,
    )
  if (
    declarations.some(
      (source) => jsonEquals(source.input.jsonSchema(), first.input.jsonSchema()) === false,
    ) === true
  )
    throw new ControlError(
      'InvalidInput',
      'Projected query sources must share an input schema',
      -32602,
    )
  const input = first.input as OpSchema<SourceInput<TSources>>
  // The default is the source's schema, including application-only validation.
  const value = options.value ?? (first.valueSchema as OpSchema<TValue>)
  const errors = options.errors ?? combineErrors(declarations.map((source) => source.errors))
  return {
    kind: 'projected',
    input,
    schema: AsyncValue(value, errors),
    valueSchema: value,
    sources,
    ...(errors !== undefined ? { errors } : {}),
    ...(options.description !== undefined ? { description: options.description } : {}),
    // eslint-disable-next-line overeng/named-args -- Implements the shared positional ProjectedQuery.project contract.
    project(appState, states, sourceInput) {
      const entries = Object.keys(sources).map((name) => {
        const source = states[name]
        if (source === undefined)
          throw new ControlError('InternalError', `Missing projected source: ${name}`, -32603)
        return [name, source] as const
      })
      const failure = entries
        .map(([, sourceState]) => sourceState)
        .find((sourceState) => sourceState._tag === 'Failure')
      const failureError =
        failure !== undefined
          ? options.errors !== undefined
            ? asyncError(failure.error, options.errors)
            : failure.error
          : undefined
      if (entries.some(([, sourceState]) => !('value' in sourceState)) === true)
        return failure !== undefined
          ? { _tag: 'Failure', stale: false, error: failureError! }
          : { _tag: 'Loading', stale: false }
      // Each source has a value and retains its declaration's output type.
      const values = Object.fromEntries(
        entries.map(([name, sourceState]) => [
          name,
          'value' in sourceState ? sourceState.value : undefined,
        ]),
      ) as SourceValues<TSources>
      const projected = select(appState, values, sourceInput)
      if (failure !== undefined)
        return { _tag: 'Failure', stale: true, error: failureError!, value: projected }
      const loading = entries
        .map(([, sourceState]) => sourceState)
        .filter((sourceState) => sourceState._tag === 'Loading')
      if (loading.length > 0) {
        const error = loading.find(
          (sourceState) => sourceState.stale === true && sourceState.error !== undefined,
        )
        return {
          _tag: 'Loading',
          stale: true,
          value: projected,
          ...(error?.stale === true && error.error !== undefined
            ? {
                error:
                  options.errors !== undefined
                    ? asyncError(error.error, options.errors)
                    : error.error,
              }
            : {}),
        }
      }
      return { _tag: 'Success', stale: false, value: projected }
    },
  }
}

/** Combine inherited source contracts without weakening the single-schema application validator. */
export const combineErrors = (schemas: readonly (OpSchema | undefined)[]): OpSchema | undefined => {
  if (schemas.length === 0 || schemas.some((schema) => schema === undefined) === true)
    return undefined
  if (schemas.length === 1) return schemas[0]
  return documentSchema({
    anyOf: schemas.map((schema, index) =>
      nested({ document: schema!.jsonSchema(), pointer: `/anyOf/${index}` }),
    ),
  })
}
