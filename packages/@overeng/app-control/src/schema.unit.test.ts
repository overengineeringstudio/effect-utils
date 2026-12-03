import { Schema } from 'effect'
import { test, expect } from 'vitest'

import { defineApp } from './app.ts'
import { AsyncValue, asyncQuery } from './async.ts'
import { Control } from './registry.ts'
import {
  standard,
  documentSchema,
  parse,
  parseSync,
  effectSchemas,
  Empty,
  Null,
  TaskRef,
} from './schema.ts'

test('structural Standard Schema validator belongs to its vendor, including async validation', async () => {
  const schema = standard<{ id: string }>(
    {
      '~standard': {
        version: 1,
        vendor: 'independent-vendor',
        validate: async (value) => {
          if (
            value !== null &&
            typeof value === 'object' &&
            'id' in value &&
            typeof value.id === 'string'
          )
            return { value: { id: value.id } }
          return { issues: [{ message: 'id required' }] }
        },
      },
    },
    { type: 'object', properties: { id: { type: 'string' } }, required: ['id'] },
  )
  expect(await parse(schema, { id: 'work-01' })).toEqual({ id: 'work-01' })
  await expect(parse(schema, { id: false })).rejects.toMatchObject({ tag: 'InvalidInput' })
  expect(() => parseSync(schema, { id: 'work-01' })).toThrow('synchronously')
  const own = effectSchemas(Schema)
  expect(parseSync(own(Schema.Struct({})), {})).toEqual({})
  expect(parseSync(own(Schema.Finite), 12)).toBe(12)
})

test('description annotations, warnings, examples, stable schema hash and override', () => {
  const warnings: string[] = []
  const input = documentSchema<{ theme: string }>({
    type: 'object',
    description: 'Choose a theme.',
    properties: { theme: { enum: ['light', 'dark'] } },
    required: ['theme'],
    examples: [{ theme: 'dark' }],
  })
  const control = new Control(
    { app: 'metadata', build: { id: 'build-42' } },
    { warn: (warning) => warnings.push(warning) },
  )
  control.action('setTheme', { input, output: Null, effect: 'write' }, () => null)
  expect(control.describe().ops[0]).toMatchObject({
    description: 'Choose a theme.',
    examples: [{ input: { theme: 'dark' } }],
  })
  const first = control.identity.build.machineVersion
  expect(first).toMatch(/^build-42-[0-9a-f]{12}$/)
  control.query('currentValue', { output: Empty }, () => ({}))
  expect(warnings).toEqual([
    'appctl: currentValue has no description annotation; using humanized name',
  ])
  expect(control.describe().ops.find((op) => op.name === 'currentValue')!.description).toBe(
    'Current Value.',
  )
  expect(control.identity.build.machineVersion).not.toBe(first)
  const override = new Control({ app: 'metadata', build: { machineVersion: 'owner-version' } })
  expect(override.identity.build.machineVersion).toBe('owner-version')
})

test('TaskRef and async values reject loose envelopes and stale flag contradictions', () => {
  expect(parseSync(TaskRef, { id: 1, name: 'sync' })).toEqual({ id: 1, name: 'sync' })
  expect(() => parseSync(TaskRef, { id: 1, name: 'sync', extra: true })).toThrow()
  const value = AsyncValue(documentSchema<string>({ type: 'string' }))
  expect(parseSync(value, { _tag: 'Loading', stale: false })).toEqual({
    _tag: 'Loading',
    stale: false,
  })
  expect(parseSync(value, { _tag: 'Loading', stale: true, value: 'old' })).toMatchObject({
    value: 'old',
  })
  expect(() => parseSync(value, { _tag: 'Loading', stale: false, value: 'old' })).toThrow()
  expect(() =>
    parseSync(value, {
      _tag: 'Failure',
      stale: true,
      error: { tag: 'Network', message: 'offline' },
    }),
  ).toThrow()
})

test('multiple data commits inside a command publish one atomic revision; independent commits notify', async () => {
  let value = 0
  const listeners = new Set<() => void>()
  const app = defineApp({
    identity: { app: 'batch' },
    state: {
      get: () => value,
      subscribeCommits: (listener) => {
        listeners.add(listener)
        return () => {
          listeners.delete(listener)
        }
      },
    },
    queries: {
      first: {
        schema: documentSchema<number>({ type: 'number' }),
        description: 'Value.',
        select: (state) => state,
      },
      second: {
        schema: documentSchema<number>({ type: 'number' }),
        description: 'Double.',
        select: (state) => state * 2,
      },
    },
    commands: {
      incrementTwice: {
        input: Empty,
        description: 'Two updates in one command.',
        run: () => {
          value++
          for (const listener of listeners) listener()
          expect(app.queries.first.get().value).toBe(0)
          value++
          for (const listener of listeners) listener()
        },
      },
    },
  })
  const observed: number[] = []
  const stop = app.queries.first.subscribe(() => observed.push(app.queries.first.get().revision))
  try {
    const receipt = await app.commands.incrementTwice({})
    expect(receipt.revision).toBe(1)
    expect(observed).toEqual([1])
    expect(app.snapshot()).toEqual({
      revision: 1,
      queries: [
        { name: 'first', input: {}, value: 2 },
        { name: 'second', input: {}, value: 4 },
      ],
    })
    value++
    for (const listener of listeners) listener()
    expect(app.queries.first.get()).toEqual({ value: 3, revision: 2 })
    expect(observed).toEqual([1, 2])
  } finally {
    stop()
    app.dispose()
  }
})

test('async query cache shares fetches and retains stale values on a failed refetch', async () => {
  const first = Promise.withResolvers<string>(),
    second = Promise.withResolvers<string>()
  let calls = 0
  const detail = asyncQuery(
    documentSchema<{ id: string }>({
      type: 'object',
      properties: { id: { type: 'string' } },
      required: ['id'],
    }),
    documentSchema<string>({ type: 'string' }),
    () => (++calls === 1 ? first.promise : second.promise),
    { description: 'Remote detail.' },
  )
  const app = defineApp({
    identity: { app: 'async-test' },
    state: { get: () => 0, subscribeCommits: () => () => {} },
    queries: { detail },
    commands: {
      refetch: {
        input: Empty,
        output: TaskRef,
        description: 'Refetch.',
        run: (ctx) => ctx.refetch(detail, { id: 'a' }),
      },
    },
  })
  try {
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({ _tag: 'Loading', stale: false })
    app.queries.detail.get({ id: 'a' })
    expect(calls).toBe(1)
    first.resolve('old')
    await app.idle()
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 'old',
    })
    await app.commands.refetch({})
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: 'old',
    })
    second.reject({ tag: 'Offline', message: 'Network unavailable' })
    const idle = await app.idle()
    expect(idle.tasks).toContainEqual(
      expect.objectContaining({
        status: 'failed',
        error: { tag: 'Offline', message: 'Network unavailable' },
      }),
    )
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({
      _tag: 'Failure',
      stale: true,
      value: 'old',
      error: { tag: 'Offline', message: 'Network unavailable' },
    })
  } finally {
    app.dispose()
  }
})
