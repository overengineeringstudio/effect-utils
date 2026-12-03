import { expect, test } from 'vitest'

import { defineApp, type Task } from './app.ts'
import { asyncQuery, projectedQuery } from './async.ts'
import { documentSchema, Empty } from './schema.ts'

const NumberValue = documentSchema<number>({ type: 'number' })
const Input = documentSchema<{ id: string; value: number }>({
  type: 'object',
  additionalProperties: false,
  properties: { id: { type: 'string' }, value: { type: 'number' } },
  required: ['id', 'value'],
})
const Rejected = documentSchema<{ _tag: 'Rejected'; message: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { _tag: { const: 'Rejected' }, message: { type: 'string' } },
  required: ['_tag', 'message'],
})
const Conflict = documentSchema<{ _tag: 'Conflict'; message: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { _tag: { const: 'Conflict' }, message: { type: 'string' } },
  required: ['_tag', 'message'],
})
const rejected = { _tag: 'Rejected', message: 'server refused' }
const conflict = { _tag: 'Conflict', message: 'version changed' }
const store = (initial = 0) => {
  let value = initial
  const listeners = new Set<() => void>()
  return {
    get: () => value,
    set: (next: number) => {
      value = next
      for (const listener of listeners) listener()
    },
    subscribeCommits: (listener: () => void) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
  }
}

test.each([
  { outcome: 'success', sameKey: true },
  { outcome: 'failure', sameKey: true },
  { outcome: 'success', sameKey: false },
  { outcome: 'failure', sameKey: false },
] as const)(
  'preserves the later intent on $outcome (sameKey=$sameKey)',
  async ({ outcome, sameKey }) => {
    const state = store(1)
    const first = Promise.withResolvers<void>()
    const second = Promise.withResolvers<void>()
    const secondStarted = Promise.withResolvers<void>()
    const firstSettled = Promise.withResolvers<void>()
    const calls: number[] = []
    const app = defineApp({
      identity: { app: 'overlay-queue' },
      state,
      errors: Rejected,
      warn: () => {},
      queries: { count: { schema: NumberValue, select: (value: number) => value } },
      commands: {
        change: {
          input: Input,
          key: ({ id }) => id,
          optimistic:
            ({ value }) =>
            (current) =>
              value === 1 ? current + 1 : current * 2,
          // eslint-disable-next-line overeng/named-args -- Implements the core positional task callback contract.
          task: async (_ctx, { value }) => {
            calls.push(value)
            if (value === 1) {
              await first.promise
              if (outcome === 'failure') throw rejected
            } else {
              secondStarted.resolve()
              await second.promise
            }
          },
        },
      },
    })
    const stop = app.subscribe(() => {
      const task = app.commands.change.task('one').value
      if (task?.status === 'done' || task?.status === 'failed') firstSettled.resolve()
    })
    try {
      const one = await app.commands.change({ id: 'one', value: 1 })
      expect(app.queries.count.get().value).toBe(2)
      expect(state.get()).toBe(1)
      const later = { id: sameKey === true ? 'one' : 'two', value: 2 }
      const two = await app.commands.change(later)
      const duplicate = await app.commands.change(later)
      expect(duplicate.result).toEqual(two.result)
      expect(two.result).not.toEqual(one.result)
      expect(calls).toEqual(sameKey === true ? [1] : [1, 2])
      // Both layers compose in issue order, while only same-key task work serializes.
      expect(app.queries.count.get().value).toBe(4)
      expect(await app.control.call('app.query', { name: 'count' })).toMatchObject({ value: 4 })
      expect(app.queries.tasks.get().value.map(({ status }) => status)).toEqual([
        'pending',
        'pending',
      ])
      const idle = app.idle()
      let idleDone = false
      void idle.then(() => {
        idleDone = true
      })
      first.resolve()
      if (sameKey === false) await firstSettled.promise
      await secondStarted.promise
      expect(calls).toEqual([1, 2])
      expect(idleDone).toBe(false)
      expect(state.get()).toBe(1)
      expect(app.queries.count.get().value).toBe(2)
      expect(await app.control.call('app.query', { name: 'count' })).toMatchObject({ value: 2 })
      const history = (await app.control.call('app.tasks')) as { value: Task[] }
      expect(history.value.map(({ status }) => status)).toEqual([
        outcome === 'success' ? 'done' : 'failed',
        'pending',
      ])
      second.resolve()
      const settled = await idle
      expect(settled.tasks).toHaveLength(2)
      expect(app.queries.count.get().value).toBe(1)
      expect(state.get()).toBe(1)
    } finally {
      first.resolve()
      second.resolve()
      await app.idle()
      stop()
      app.dispose()
    }
  },
)

test('failed identical intents reuse their UUID, while a changed intent or success starts a fresh identity', async () => {
  const keys: string[] = []
  let attempts = 0
  const app = defineApp({
    identity: { app: 'intent-keys' },
    state: store(),
    errors: Rejected,
    warn: () => {},
    queries: {},
    commands: {
      save: {
        input: Input,
        key: ({ id }) => id,
        // eslint-disable-next-line overeng/named-args -- Implements the core positional task callback contract.
        task: (ctx, _input) => {
          keys.push(ctx.idempotencyKey)
          if (++attempts < 3) throw rejected
        },
      },
    },
  })
  try {
    for (let attempt = 0; attempt < 4; attempt++) {
      // eslint-disable-next-line no-await-in-loop -- Explicit retries begin only after observing the prior outcome.
      await app.commands.save({ id: 'one', value: 1 })
      // eslint-disable-next-line no-await-in-loop -- Observe failure/success before deciding whether the next invocation is a retry.
      await app.idle()
    }
    expect(keys[0]).toMatch(/^[a-f0-9-]{36}$/)
    expect(keys[1]).toBe(keys[0])
    expect(keys[2]).toBe(keys[0])
    expect(keys[3]).not.toBe(keys[0])
    await app.commands.save({ id: 'one', value: 2 })
    await app.idle()
    expect(keys[4]).not.toBe(keys[3])
    expect(app.commands.save.task('one').value?.idempotencyKey).toBe(keys[4])
  } finally {
    app.dispose()
  }
})

test('default errors flow into async sources and projections, with per-query and per-command overrides', async () => {
  const inherited = asyncQuery(Empty, NumberValue, async () => {
    throw rejected
  })
  const overridden = asyncQuery(
    Empty,
    NumberValue,
    async () => {
      throw conflict
    },
    { errors: Conflict },
  )
  const projected = projectedQuery(
    { inherited, overridden },
    (_state: number, values) => values.inherited + values.overridden,
  )
  const app = defineApp({
    identity: { app: 'default-errors' },
    state: store(),
    errors: Rejected,
    warn: () => {},
    queries: { inherited, overridden, projected },
    commands: {
      saveInherited: {
        input: Empty,
        task: () => {
          throw rejected
        },
      },
      saveOverride: {
        input: Empty,
        errors: Conflict,
        task: () => {
          throw conflict
        },
      },
      unexpected: {
        input: Empty,
        errors: Conflict,
        task: () => {
          throw rejected
        },
      },
    },
  })
  try {
    app.queries.projected.get({})
    await app.commands.saveInherited({})
    await app.commands.saveOverride({})
    await app.commands.unexpected({})
    await app.idle()
    expect(app.queries.inherited.get({}).value).toMatchObject({
      _tag: 'Failure',
      error: { tag: 'Rejected', data: rejected },
    })
    expect(app.queries.overridden.get({}).value).toMatchObject({
      _tag: 'Failure',
      error: { tag: 'Conflict', data: conflict },
    })
    expect(app.queries.projected.get({}).value).toMatchObject({
      _tag: 'Failure',
      error: { tag: 'Rejected', data: rejected },
    })
    expect(await app.control.call('app.query', { name: 'projected' })).toMatchObject({
      value: { _tag: 'Failure' },
    })
    expect(app.commands.saveInherited.task().value?.error).toMatchObject({
      tag: 'Rejected',
      data: rejected,
    })
    expect(app.commands.saveOverride.task().value?.error).toMatchObject({
      tag: 'Conflict',
      data: conflict,
    })
    expect(app.commands.unexpected.task().value?.error).toEqual({
      tag: 'TaskFailed',
      message: rejected.message,
    })
    const ops = app.control.describe().ops
    expect(ops.find(({ name }) => name === 'inherited')?.errors).toEqual(Rejected.jsonSchema())
    expect(ops.find(({ name }) => name === 'overridden')?.errors).toEqual(Conflict.jsonSchema())
  } finally {
    app.dispose()
  }
})

test('a throwing overlay releases the flight and drops the failed layer without starting work', async () => {
  const state = store()
  let broken = true,
    calls = 0
  const app = defineApp({
    identity: { app: 'broken-overlay' },
    state,
    warn: () => {},
    queries: {},
    commands: {
      save: {
        input: Input,
        key: ({ id }) => id,
        optimistic:
          ({ value }) =>
          () => {
            if (broken === true) throw new TypeError('bad projection')
            return value
          },
        task: () => {
          calls++
        },
      },
    },
  })
  try {
    await expect(app.commands.save({ id: 'one', value: 1 })).rejects.toThrow('bad projection')
    const failed = app.commands.save.task('one').value
    expect(failed).toMatchObject({
      status: 'failed',
      error: { tag: 'TaskFailed', message: 'bad projection' },
    })
    expect(calls).toBe(0)
    broken = false
    await app.commands.save({ id: 'one', value: 1 })
    await app.idle()
    expect(calls).toBe(1)
    expect(app.commands.save.task('one').value?.idempotencyKey).toBe(failed?.idempotencyKey)
    expect(state.get()).toBe(0)
  } finally {
    app.dispose()
  }
})
