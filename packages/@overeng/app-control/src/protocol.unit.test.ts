import { Schema } from 'effect'
import { test, expect } from 'vitest'

import { pretty } from './cli.ts'
import { validateDocument, matches, parseRequest, failure } from './protocol.ts'
import { Control } from './registry.ts'
import { documentSchema, effectSchemas } from './schema.ts'
test('canonical empty schema accepts only an object', () => {
  const schema = effectSchemas(Schema)(Schema.Struct({})).jsonSchema()
  expect(schema.type).toBe('object')
  expect(() => validateDocument(schema, {})).not.toThrow()
  expect(() => validateDocument(schema, null)).toThrow()
})
test('predicates use JSON pointer escaping and structural equality', () => {
  expect(
    matches(
      { 'a/b': { '~key': [1, { n: 2 }] } },
      { pointer: '/a~1b/~0key', op: 'contains', value: { n: 2 } },
    ),
  ).toBe(true)
  expect(matches({ x: 3 }, { pointer: '/x', op: 'gte', value: 3 })).toBe(true)
  expect(matches({}, { pointer: '/x', op: 'exists', value: false })).toBe(true)
  expect(() => matches({}, { pointer: 'invalid', op: 'exists' })).toThrow()
})
test('malformed JSON produces a tagged parse error', () => {
  try {
    parseRequest('{')
    throw new Error('expected parse failure')
  } catch (error) {
    expect(failure(null, error)).toMatchObject({
      error: { code: -32700, data: { tag: 'ParseError' } },
    })
  }
})
test('default formatting bounds strings, arrays and lines', () => {
  const text = pretty({
    rows: Array.from({ length: 100 }, (_, id) => ({ id, text: 'x'.repeat(1000) })),
  })
  expect(text.split('\n').length).toBeLessThanOrEqual(60)
  expect(text).toContain('more')
  expect(text).not.toContain('x'.repeat(201))
})

test.each([
  { schema: { type: 'integer', exclusiveMinimum: 0 }, expected: 1 },
  { schema: { type: 'integer', exclusiveMinimum: 1.5 }, expected: 2 },
  { schema: { type: 'integer', minimum: 1.5 }, expected: 2 },
  { schema: { type: 'integer', minimum: 3, exclusiveMinimum: 4 }, expected: 5 },
  { schema: { type: 'integer', exclusiveMaximum: -1 }, expected: -2 },
  {
    schema: {
      type: 'integer',
      minimum: -9007199254740991,
      maximum: 9007199254740991,
      allOf: [{ exclusiveMinimum: 0 }],
    },
    expected: 1,
  },
  { schema: { type: 'integer', allOf: [{ minimum: 10 }, { minimum: 0 }] }, expected: 10 },
  {
    schema: {
      type: 'number',
      allOf: [{ exclusiveMinimum: 0 }, { allOf: [{ exclusiveMaximum: 0.2 }] }],
    },
    expected: 0.1,
  },
  { schema: { type: 'number', minimum: 0.1, maximum: 0.2 }, expected: 0.1 },
  { schema: { type: 'number', exclusiveMinimum: 0, exclusiveMaximum: 0.2 }, expected: 0.1 },
  { schema: { type: 'number', exclusiveMinimum: 0 }, expected: 1 },
  { schema: { type: 'number', exclusiveMaximum: 0 }, expected: -1 },
] as const)('discovery produces a valid example for $schema', ({ schema, expected }) => {
  const control = new Control({ app: 'numeric-examples' }, { warn: () => {} })
  const input = documentSchema<number>(schema)
  control.query(
    'read',
    {
      input,
      output: documentSchema<null>({ type: 'null' }),
      description: 'Read a bounded numeric value.',
    },
    () => null,
  )
  expect(control.describe().ops[0]!.examples).toEqual([{ input: expected }])
})
