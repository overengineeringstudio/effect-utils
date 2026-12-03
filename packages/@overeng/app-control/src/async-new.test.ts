import { test, expect } from 'vitest'

import { AsyncValue, asyncError, asyncErrorSchema, asyncQuery, projectedQuery } from './async.ts'
import { ControlError, failure, result, validateDocument } from './protocol.ts'
import { Control } from './registry.ts'
import { documentSchema, Empty, parseSync } from './schema.ts'

const input = documentSchema<{ id: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { id: { type: 'string' } },
  required: ['id'],
})
const number = documentSchema<number>({ type: 'number' })
const rejected = documentSchema<{ _tag: 'Rejected'; message: string; id: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { _tag: { const: 'Rejected' }, message: { type: 'string' }, id: { type: 'string' } },
  required: ['_tag', 'message', 'id'],
})
const payload = { _tag: 'Rejected' as const, message: 'Not allowed', id: 'a' }
const error = { tag: 'Rejected', message: 'Not allowed', data: payload }

test('tagged errors preserve their validated data and reject mismatched payloads', () => {
  expect(asyncError(payload, rejected)).toEqual(error)
  expect(parseSync(asyncErrorSchema(rejected), error)).toEqual(error)
  expect(asyncError({ ...payload, id: 1 }, rejected)).toEqual({
    tag: 'TaskFailed',
    message: 'Not allowed',
  })
  expect(() => parseSync(asyncErrorSchema(rejected), { ...error, tag: 'Offline' })).toThrow()
  expect(() =>
    validateDocument(asyncErrorSchema(rejected).jsonSchema(), {
      ...error,
      data: { ...payload, id: 1 },
    }),
  ).toThrow()
})

test('stale loading carries validated errors while fresh loading cannot carry one', () => {
  const schema = AsyncValue(number, rejected)
  const loading = { _tag: 'Loading', stale: true, value: 3, error }
  expect(parseSync(schema, loading)).toEqual(loading)
  expect(() => parseSync(schema, { ...loading, error: { ...error, data: {} } })).toThrow()
  expect(() => parseSync(schema, { _tag: 'Loading', stale: false, error })).toThrow()
})

test('projection infers source inputs and values and keeps retry errors', () => {
  const source = asyncQuery(input, number, async ({ id }) => id.length, {
    refetch: 'refresh',
    errors: rejected,
    description: 'Read length.',
  })
  const query = projectedQuery(
    { source },
    (state: { offset: number }, values, selected) =>
      state.offset + values.source + selected.id.length,
  )
  expect(query.input).toBe(input)
  expect(query.valueSchema.jsonSchema()).toEqual(number.jsonSchema())
  const loading = query.project(
    { offset: 2 },
    { source: { _tag: 'Loading', stale: true, value: 3, error } },
    { id: 'a' },
  )
  expect(loading).toEqual({ _tag: 'Loading', stale: true, value: 6, error })
  expect(parseSync(query.schema, loading)).toEqual(loading)
  expect(source.refetch).toBe('refresh')
  expect(source.errors).toBe(rejected)
})

test('projection output overrides and nested schema references validate', () => {
  const recursive = documentSchema<{ count: number }>({
    type: 'object',
    properties: { count: { $ref: '#/$defs/count' } },
    required: ['count'],
    $defs: { count: { type: 'number' } },
  })
  const source = asyncQuery(input, number, async () => 1)
  const query = projectedQuery(
    { source },
    (_state: unknown, values) => ({ count: values.source }),
    { value: recursive },
  )
  const success = query.project(
    {},
    { source: { _tag: 'Success', stale: false, value: 3 } },
    { id: 'a' },
  )
  expect(parseSync(query.schema, success)).toEqual({
    _tag: 'Success',
    stale: false,
    value: { count: 3 },
  })
})

test('registry describes generated refetch and keyed command metadata and validates errors', async () => {
  const control = new Control({ app: 'async-contract' })
  control.action(
    'refresh',
    {
      input: Empty,
      output: number,
      errors: rejected,
      refetches: 'detail',
      key: true,
      effect: 'write',
      description: 'Refresh detail.',
    },
    () => {
      throw payload
    },
  )
  expect(control.describe().ops[0]).toMatchObject({
    errors: rejected.jsonSchema(),
    refetches: 'detail',
    key: true,
  })
  const response = await control.handle({
    jsonrpc: '2.0',
    id: 1,
    method: 'app.invoke',
    params: { name: 'refresh', input: {} },
  })
  expect(response).toMatchObject({ error: { data: error } })
  expect(() => result(response)).toThrow(ControlError)
  try {
    result(response)
  } catch (caught) {
    expect(caught).toMatchObject({ tag: 'Rejected', data: payload })
  }
  expect(failure(1, new ControlError('Rejected', 'Not allowed', -32000, payload))).toMatchObject({
    error: { data: error },
  })
})
