import { Schema } from 'effect'
import { describe, expect, it } from 'vitest'

import { ChangelogCompileError, compileChangelog, type ChangelogProjection } from './compiler.ts'
import { makeChangelogContract, manifestJsonSchema, NonEmptyTrimmedString } from './contract.ts'

const contract = makeChangelogContract({
  product: 'product',
  text: NonEmptyTrimmedString,
  fields: {
    audience: Schema.Literals(['public', 'private']),
    forbidden: Schema.Boolean,
    notes: Schema.optionalKey(Schema.String),
  },
})
const privateSentinel = 'PRIVATE_SENTINEL_NEVER_PUBLISH'
const registrations = [
  {
    file: '2026-12-01-public.ts',
    source: { title: 'Public', summary: 'Visible', audience: 'public', forbidden: false },
  },
  {
    file: '2026-12-01-private.ts',
    source: {
      title: privateSentinel,
      summary: privateSentinel,
      audience: 'private',
      forbidden: true,
    },
  },
] as const
const projection: ChangelogProjection<
  string,
  { readonly audience: 'public' | 'private'; readonly forbidden: boolean }
> = {
  include: (entry) => entry.audience === 'public',
  forbid: (entry) => entry.forbidden,
}

describe('product publication projections', () => {
  it('never emits private sentinel bytes into a public manifest', () => {
    const result = compileChangelog({
      contract,
      registrations,
      machineVersion: 'build-1',
      projection,
    })
    expect(result.bytes).not.toContain(privateSentinel)
    expect(result.manifest.entries.map((entry) => entry.title)).toEqual(['Public'])
  })

  it('fails closed rather than silently dropping a forbidden selected entry', () => {
    expect(() =>
      compileChangelog({
        contract,
        registrations,
        machineVersion: 'build-1',
        projection: { ...projection, include: () => true },
      }),
    ).toThrow(ChangelogCompileError)
  })

  it.each([undefined, null, 0, 'yes'])(
    'never includes a non-boolean predicate result %s',
    (result) => {
      const compiled = Reflect.apply(compileChangelog, undefined, [
        {
          contract,
          registrations,
          machineVersion: 'v',
          projection: { include: () => result },
        },
      ])
      expect(compiled.bytes).not.toContain(privateSentinel)
      expect(compiled.manifest.entries).toEqual([])
    },
  )

  it.each([undefined, null, 0, 'private', true])('rejects non-false guard result %s', (result) => {
    expect(() =>
      Reflect.apply(compileChangelog, undefined, [
        {
          contract,
          registrations,
          machineVersion: 'v',
          projection: { include: () => true, forbid: () => result },
        },
      ]),
    ).toThrow(ChangelogCompileError)
  })

  it('retains the complete manifest when no projection is requested', () => {
    expect(
      compileChangelog({ contract, registrations, machineVersion: 'build-1' }).bytes,
    ).toContain(privateSentinel)
  })

  it('does not require rendered images for excluded entries', () => {
    const excluded = {
      ...registrations[1],
      source: {
        ...registrations[1].source,
        screenshot: { alt: privateSentinel, crop: { target: '#private' }, annotations: [] },
      },
    }
    expect(
      compileChangelog({
        contract,
        registrations: [excluded],
        machineVersion: 'build-1',
        projection,
      }).manifest.entries,
    ).toEqual([])
  })
})

describe('manifestJsonSchema', () => {
  it('exports a standalone strict draft-2020-12 product schema', () => {
    const schema = manifestJsonSchema(contract)
    expect(schema.$schema).toBe('https://json-schema.org/draft/2020-12/schema')
    expect(schema.properties).toMatchObject({
      schemaVersion: { enum: [1] },
      product: { enum: ['product'] },
    })
    expect(schema.additionalProperties).toBe(false)
    const bytes = JSON.stringify(schema)
    expect(bytes).toContain('audience')
    expect(bytes).toContain('private')
    expect(bytes).toContain('$defs')
  })

  it('rejects null screenshots and optional product fields, and excess entry keys', () => {
    const schema = manifestJsonSchema(contract)
    expect(schema.properties).toMatchObject({
      entries: {
        items: {
          additionalProperties: false,
          properties: { screenshot: { type: 'object' }, notes: { type: 'string' } },
        },
      },
    })
    const manifest = compileChangelog({ contract, registrations, machineVersion: 'v' }).manifest
    for (const invalid of [
      { screenshot: null },
      { notes: null },
      { extra: 'unexpected' },
      { screenshot: null, extra: true },
    ]) {
      expect(() =>
        contract.decodeManifest({
          ...manifest,
          entries: [{ ...manifest.entries[0], ...invalid }],
        }),
      ).toThrow()
    }
  })

  it.each([
    Schema.optional(Schema.String),
    Schema.UndefinedOr(Schema.String),
    Schema.Struct({ nested: Schema.optional(Schema.String) }),
    Schema.Array(Schema.UndefinedOr(Schema.String)),
    Schema.OptionFromUndefinedOr(Schema.String),
  ])('rejects undefined anywhere in the encoded product field at construction', (field) => {
    expect(() =>
      makeChangelogContract({
        product: 'invalid',
        text: Schema.String,
        fields: { notes: field },
      }),
    ).toThrow(/notes.*Schema.optionalKey/)
  })
})
