import assert from 'node:assert/strict'
import test from 'node:test'
import { compileDocuments } from '../src/compiler.mjs'
import { fingerprint } from '../src/artifacts.mjs'

const object = (properties, required = Object.keys(properties)) => ({ type: 'object', properties, required, additionalProperties: false })
const tagged = (tag, properties = {}) => object({ _tag: { type: 'string', enum: [tag] }, ...properties })
const compile = (schema, options = {}) => compileDocuments({ documents: { Example: schema }, ...options })

test('rejects every unsupported keyword rather than dropping validation', () => {
  for (const schema of [{ type: 'string', format: 'date-time' }, { type: 'number', multipleOf: 2 }, { allOf: [{ type: 'string' }] }, { $ref: '#/$defs/Missing' }, { type: 'array', items: { type: 'string' }, uniqueItems: true }]) assert.throws(() => compile(schema), /Unsupported/)
})
test('preserves scalar constraints inside unions and arrays', () => {
  const source = compile(object({ values: { type: 'array', items: { type: 'string', minLength: 1 } }, maybe: { anyOf: [{ type: 'string', minLength: 2 }, { type: 'null' }] } }))
  assert.match(source, /value\.unicodeScalars\.count >= 1/)
  assert.match(source, /value\.unicodeScalars\.count >= 2/)
  assert.match(source, /WireNull/)
})
test('optional keys use presence-aware decoding; required keys still decode', () => {
  const source = compile(object({ required: { type: 'string' }, optional: { type: 'boolean' } }, ['required']))
  assert.match(source, /c\.contains\(WireKey\("optional"\)\)/)
  assert.match(source, /decode\(String\.self/)
  assert.match(source, /allSatisfy/)
})
test('tagged union unknown fallback is explicit and only used for unknown tags', () => {
  const schema = { anyOf: [tagged('one'), tagged('two', { count: { type: 'integer' } })] }
  assert.doesNotMatch(compile(schema), /case unrecognized/)
  assert.match(compile(schema, { unknownTags: { Example: '_tag' } }), /case unrecognized\(WireJSON\)/)
  assert.throws(() => compile(schema, { unknownTags: { Example: 'kind' } }), /Invalid unknown tag/)
})
test('JSON values are recursive, but arbitrary recursive domain schemas fail closed', () => {
  assert.match(compile(object({ json: {}, record: { type: 'object' } })), /\[String: WireJSON\]/)
  assert.throws(() => compile({ schema: { $ref: '#/$defs/Node' }, definitions: { Node: object({ child: { $ref: '#/$defs/Node' } }) } }), /recursive reference/)
})
test('ambiguous unions fail; anyOf duplicates normalize without changing acceptance', () => {
  assert.throws(() => compile({ anyOf: [{ type: 'number' }, { type: 'integer' }] }), /Unsupported/)
  assert.throws(() => compile({ oneOf: [{ type: 'null' }, { type: 'null' }] }), /Unsupported/)
  assert.doesNotThrow(() => compile({ anyOf: [{ type: 'string' }, { type: 'null' }, { type: 'null' }] }))
})
test('fingerprints ignore caller property insertion order but include all semantic inputs', () => {
  assert.equal(fingerprint({ a: '1', b: '2' }), fingerprint({ b: '2', a: '1' }))
  assert.notEqual(fingerprint({ a: '1' }), fingerprint({ a: '2' }))
})

test('Swift literals are escaped and compared by exact UTF-16 identity', () => {
  const source = compile(object({ text: { type: 'string', enum: ['é', '\b', '\\(interpolation)'] } }))
  assert.match(source, /utf16\.elementsEqual/)
  assert.ok(source.includes('\\u{e9}'))
  assert.ok(source.includes('\\u{8}'))
})

test('false and malformed schema shapes never widen to unrestricted JSON', () => {
  for (const schema of [false, [], { type: 'string', enum: [] }]) assert.throws(() => compile(schema), /Unsupported/)
  assert.doesNotThrow(() => compile(true))
})
