import { Schema } from 'effect'
import { test, expect } from 'vitest'

import { pretty } from './cli.ts'
import { validateDocument, matches, parseRequest, failure } from './protocol.ts'
import { effectSchemas } from './schema.ts'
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
