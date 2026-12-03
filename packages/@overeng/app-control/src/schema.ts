import type * as EffectSchema from 'effect/Schema'
import type { StandardSchemaV1 } from 'effect/StandardSchema'

import { ControlError, validateDocument, type JsonDocument } from './protocol.ts'

export type { StandardSchemaV1 } from 'effect/StandardSchema'
/** Standard Schema validator paired with its portable wire schema. */
export interface OpSchema<TValue = unknown> extends StandardSchemaV1<unknown, TValue> {
  jsonSchema(): JsonDocument
}
/** Decoded output type of an operation schema. */
export type Output<TSchema extends OpSchema> = StandardSchemaV1.InferOutput<TSchema>
const dialect = 'https://json-schema.org/draft/2020-12/schema'
/** Wire schema for an operation with no input fields. */
export const emptyDocument: JsonDocument = {
  $schema: dialect,
  type: 'object',
  properties: {},
  additionalProperties: false,
}
/** Wire schema for a null operation result. */
export const nullDocument: JsonDocument = { $schema: dialect, type: 'null' }
/** Wire schema for a named task reference. */
export const taskRefDocument: JsonDocument = {
  $schema: dialect,
  title: 'TaskRef',
  type: 'object',
  additionalProperties: false,
  properties: { id: { type: 'integer', minimum: 1 }, name: { type: 'string', minLength: 1 } },
  required: ['id', 'name'],
}
/** Stable reference to a task owned by this app instance. */
export interface TaskRef {
  readonly id: number
  readonly name: string
}

/** Attach a portable schema document to a Standard Schema validator. */
// eslint-disable-next-line overeng/named-args -- Preserve the public positional schema adapter API.
export const standard = <TValue>(
  schema: StandardSchemaV1<unknown, TValue>,
  emit: JsonDocument | (() => JsonDocument),
): OpSchema<TValue> => {
  const document = { $schema: dialect, ...(typeof emit === 'function' ? emit() : emit) }
  return { '~standard': schema['~standard'], jsonSchema: () => document }
}
/** Build a Standard Schema validator from a portable JSON Schema document. */
export const documentSchema = <TValue = unknown>(document: JsonDocument): OpSchema<TValue> =>
  standard<TValue>(
    {
      '~standard': {
        version: 1,
        vendor: 'appctl-json-schema',
        validate: (value): StandardSchemaV1.Result<TValue> => {
          try {
            return { value: validateDocument(document, value) as TValue }
          } catch (error) {
            return { issues: [{ message: String(error) }] }
          }
        },
      },
    },
    document,
  )
/** Empty-object operation input schema. */
export const Empty = documentSchema<Record<string, never>>(emptyDocument)
/** Null operation output schema. */
export const Null = documentSchema<null>(nullDocument)
/** Named task-reference operation schema. */
export const TaskRef = documentSchema<TaskRef>(taskRefDocument)

/** Bind once inside a stack library to ITS Effect namespace, never the core's installed copy. */
export const effectSchemas =
  (api: Pick<typeof EffectSchema, 'toStandardSchemaV1' | 'toJsonSchemaDocument'>) =>
  <TSchema extends EffectSchema.ConstraintDecoder<unknown>>(
    schema: TSchema,
  ): OpSchema<TSchema['Type']> => {
    const validator = api.toStandardSchemaV1(schema)
    return standard(validator, () => {
      const document = api.toJsonSchemaDocument(schema, {
        referencePolicy: () => undefined,
        generateDescriptions: true,
      })
      const root = document.schema
      const empty =
        'fields' in schema &&
        typeof schema.fields === 'object' &&
        schema.fields !== null &&
        Object.keys(schema.fields).length === 0
      const normalized =
        empty === true
          ? {
              ...Object.fromEntries(Object.entries(root).filter(([key]) => key !== 'not')),
              ...emptyDocument,
            }
          : root
      return {
        ...normalized,
        $schema: dialect,
        ...(Object.keys(document.definitions).length > 0 ? { $defs: document.definitions } : {}),
      }
    })
  }

/** Validate both the wire contract and the potentially asynchronous application schema. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional parsing API.
export const parse = async <TValue>(schema: OpSchema<TValue>, value: unknown): Promise<TValue> => {
  validateDocument(schema.jsonSchema(), value)
  const parsed = await schema['~standard'].validate(value)
  if (parsed.issues !== undefined)
    throw new ControlError(
      'InvalidInput',
      parsed.issues.map((issue) => issue.message).join('; '),
      -32602,
    )
  return parsed.value
}
/** Validate a synchronous query value against wire and application constraints. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional parsing API.
export const parseSync = <TValue>(schema: OpSchema<TValue>, value: unknown): TValue => {
  validateDocument(schema.jsonSchema(), value)
  const parsed = schema['~standard'].validate(value)
  if ('then' in parsed)
    throw new ControlError('InternalError', 'Query schemas must validate synchronously', -32603)
  if (parsed.issues !== undefined)
    throw new ControlError(
      'InvalidInput',
      parsed.issues.map((issue) => issue.message).join('; '),
      -32602,
    )
  return parsed.value
}
/** Prefer explicit or annotated documentation, warning when a name must be humanized. */
// eslint-disable-next-line overeng/named-args -- Preserve the shared positional operation-description API.
export const description = (
  name: string,
  schema: OpSchema,
  explicit?: string,
  warn: (message: string) => void = console.warn,
): string => {
  const annotated = schema.jsonSchema().description
  if (explicit !== undefined && explicit.trim() !== '') return explicit
  if (typeof annotated === 'string' && annotated.trim() !== '') return annotated
  const humanized = name.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/[._-]+/g, ' ')
  warn(`appctl: ${name} has no description annotation; using humanized name`)
  return `${humanized[0]?.toUpperCase() ?? ''}${humanized.slice(1)}.`
}
