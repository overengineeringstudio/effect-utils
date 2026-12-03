import { describe, expect, it } from 'vitest'

import { defineApp, type Snapshot, type Task } from './app.ts'
import { asyncQuery, projectedQuery } from './async.ts'
import { documentSchema, Empty, parseSync } from './schema.ts'

const number = documentSchema<number>({ type: 'number' })
const input = documentSchema<{ id: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { id: { type: 'string' } },
  required: ['id'],
})
const errorSchema = documentSchema<{ _tag: 'Rejected'; message: string; id: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { _tag: { const: 'Rejected' }, message: { type: 'string' }, id: { type: 'string' } },
  required: ['_tag', 'message', 'id'],
})
const store = () => {
  let value = 0
  const listeners = new Set<() => void>()
  return {
    get: () => value,
    subscribeCommits: (listener: () => void) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    set: (next: number) => {
      value = next
      for (const listener of listeners) listener()
    },
  }
}

describe('command tasks', () => {
  it('reserves keyed flights before apply and preserves the originating input, receipt and result', async () => {
    const state = store()
    const applied = Promise.withResolvers<void>()
    const releaseApply = Promise.withResolvers<void>()
    const work = Promise.withResolvers<string>()
    let applies = 0,
      calls = 0
    const app = defineApp({
      identity: { app: 'flights' },
      state,
      warn: () => {},
      queries: { count: { schema: number, select: (value: number) => value } },
      commands: {
        save: {
          input,
          key: ({ id }) => ({ id }),
          apply: async () => {
            applies++
            state.set(1)
            applied.resolve()
            await releaseApply.promise
          },
          task: () => {
            calls++
            return work.promise
          },
        },
      },
    })
    try {
      const first = app.commands.save({ id: 'a' })
      await applied.promise
      const second = app.commands.save({ id: 'a' })
      expect(app.commands.save.task({ id: 'a' }).value).toMatchObject({
        status: 'pending',
        input: { id: 'a' },
        key: { id: 'a' },
      })
      releaseApply.resolve()
      const [one, two] = await Promise.all([first, second])
      expect(two.result).toEqual(one.result)
      expect(two.revision).toBe(one.revision + 1)
      expect([applies, calls]).toEqual([1, 1])
      work.resolve('accepted')
      await app.idle()
      expect(app.commands.save.task({ id: 'a' }).value).toMatchObject({
        name: 'save',
        status: 'done',
        result: 'accepted',
        receipt: one,
      })
      expect(app.queries.tasks.get().value).toHaveLength(1)
    } finally {
      app.dispose()
    }
  })

  it('publishes rollback while pending, then fails once with the validated structured error and permits retry', async () => {
    const state = store()
    const work = Promise.withResolvers<never>()
    const observations: { count: number; status: Task['status'] | undefined }[] = []
    let rollbackError: unknown,
      rollbacks = 0,
      calls = 0
    const app = defineApp({
      identity: { app: 'rollback' },
      state,
      warn: () => {},
      queries: { count: { schema: number, select: (value: number) => value } },
      commands: {
        save: {
          input,
          errors: errorSchema,
          key: ({ id }) => id,
          apply: () => state.set(1),
          task: () => {
            calls++
            return work.promise
          },
          rollback: (_ctx, _input, before, error) => {
            rollbacks++
            rollbackError = error
            state.set(before)
          },
        },
      },
    })
    const stop = app.subscribe(() =>
      observations.push({
        count: app.queries.count.get().value,
        status: app.commands.save.task('a').value?.status,
      }),
    )
    try {
      await app.commands.save({ id: 'a' })
      work.reject({ _tag: 'Rejected', message: 'read only', id: 'a' })
      await app.idle()
      const failed = app.commands.save.task('a').value!
      expect(failed.error).toEqual({
        tag: 'Rejected',
        message: 'read only',
        data: { _tag: 'Rejected', message: 'read only', id: 'a' },
      })
      expect(rollbackError).toBe(failed.error)
      expect(rollbacks).toBe(1)
      expect(observations).toContainEqual({ count: 0, status: 'pending' })
      expect(observations.at(-1)).toEqual({ count: 0, status: 'failed' })
      const retried = await app.commands.save({ id: 'a' })
      await app.idle()
      expect(retried.result).not.toEqual(failed.receipt!.result)
      expect(calls).toBe(2)
      expect(app.queries.tasks.get().value).toHaveLength(1)
    } finally {
      stop()
      app.dispose()
    }
  })
})

it('takes atomic parameterized frames through snapshot, returnQueries, idle and watch', async () => {
  const state = store()
  const detail = asyncQuery(input, number, async ({ id }) => (id === 'a' ? 10 : 20))
  const projected = projectedQuery({ detail }, (offset: number, values) => offset + values.detail, {
    value: number,
  })
  const app = defineApp({
    identity: { app: 'frames' },
    state,
    warn: () => {},
    queries: { detail, projected, count: { schema: number, select: (value: number) => value } },
    commands: { add: { input: Empty, run: () => state.set(state.get() + 1) } },
  })
  const selected = [
    'count',
    { name: 'projected', input: { id: 'a' } },
    { name: 'detail', input: { id: 'b' } },
  ] as const
  try {
    const loading = app.snapshot(selected)
    expect(loading.queries.map(({ name, input }) => ({ name, input }))).toEqual([
      { name: 'count', input: {} },
      { name: 'projected', input: { id: 'a' } },
      { name: 'detail', input: { id: 'b' } },
    ])
    await app.idle(selected)
    const frames: Snapshot[] = []
    const stop = app.watch((frame) => frames.push(frame), selected)
    const receipt = await app.commands.add({}, { returnQueries: selected })
    expect(receipt.queries.map(({ value }) => value)).toEqual([
      1,
      { _tag: 'Success', stale: false, value: 11 },
      { _tag: 'Success', stale: false, value: 20 },
    ])
    expect(frames.at(-1)).toEqual({ revision: receipt.revision, queries: receipt.queries })
    expect(await app.control.call('app.snapshot', { queries: selected })).toEqual(
      app.snapshot(selected),
    )
    expect((await app.idle(selected)).queries).toEqual(receipt.queries)
    stop()
  } finally {
    app.dispose()
  }
})

it('refetches only subscribed source keys and defaults imperative task names to their command', async () => {
  const state = store()
  const loads: string[] = []
  const detail = asyncQuery(
    input,
    number,
    async ({ id }) => {
      loads.push(id)
      return loads.length
    },
    { refetch: 'refreshDetail' },
  )
  const app = defineApp({
    identity: { app: 'active' },
    state,
    warn: () => {},
    queries: { detail },
    commands: {
      work: {
        input: Empty,
        output: documentSchema({
          type: 'object',
          properties: { id: { type: 'number' }, name: { type: 'string' } },
          required: ['id', 'name'],
        }),
        run: (ctx) => ctx.task(async () => 'done'),
      },
    },
  })
  try {
    app.queries.detail.get({ id: 'cold' })
    const stopOne = app.queries.detail.subscribe(() => {}, { id: 'hot' })
    const stopTwo = app.queries.detail.subscribe(() => {}, { id: 'hot' })
    await app.idle()
    expect(app.refetchActive()).toHaveLength(1)
    await app.idle()
    expect(loads).toEqual(['cold', 'hot', 'hot'])
    stopOne()
    expect(app.refetchActive()).toHaveLength(1)
    await app.idle()
    stopTwo()
    expect(app.refetchActive()).toEqual([])
    await app.commands.refreshDetail({ id: 'cold' })
    await app.idle()
    expect(loads.at(-1)).toBe('cold')
    expect((await app.commands.work({})).result).toMatchObject({ name: 'work' })
    await app.idle()
    expect(app.commands.work.task().value).toMatchObject({
      name: 'work',
      status: 'done',
      result: 'done',
    })
  } finally {
    app.dispose()
  }
})

it('retains the validated fetch error during a stale retry', async () => {
  const state = store()
  const retry = Promise.withResolvers<number>()
  let calls = 0
  const detail = asyncQuery(
    input,
    number,
    () => {
      calls++
      if (calls === 1) return Promise.resolve(7)
      if (calls === 2) return Promise.reject({ _tag: 'Rejected', message: 'offline', id: 'a' })
      return retry.promise
    },
    { refetch: 'refresh', errors: errorSchema },
  )
  const app = defineApp({
    identity: { app: 'stale' },
    state,
    queries: { detail },
    commands: {},
    warn: () => {},
  })
  try {
    app.queries.detail.get({ id: 'a' })
    await app.idle()
    await app.commands.refresh({ id: 'a' })
    await app.idle()
    const failed = app.queries.detail.get({ id: 'a' }).value
    expect(failed).toMatchObject({ _tag: 'Failure', stale: true, value: 7 })
    await app.commands.refresh({ id: 'a' })
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({ ...failed, _tag: 'Loading' })
    retry.resolve(9)
    await app.idle()
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 9,
    })
  } finally {
    retry.resolve(9)
    app.dispose()
  }
})

describe('unexpected errors with a declared error schema', () => {
  it('fails apply once and releases the keyed flight so another command can run', async () => {
    const state = store()
    let attempts = 0
    const app = defineApp({
      identity: { app: 'unexpected-apply' },
      state,
      warn: () => {},
      queries: { count: { schema: number, select: (value: number) => value } },
      commands: {
        save: {
          input,
          errors: errorSchema,
          key: ({ id }) => id,
          apply: () => {
            if (++attempts === 1) throw new TypeError('apply broke')
            state.set(1)
          },
          task: () => 'saved',
        },
      },
    })
    await expect(app.commands.save({ id: 'one' })).rejects.toThrow('apply broke')
    expect(app.commands.save.task('one').value).toMatchObject({
      status: 'failed',
      error: { tag: 'TaskFailed', message: 'apply broke' },
    })
    const receipt = await app.commands.save({ id: 'one' })
    await app.idle()
    expect(receipt.result).toMatchObject({ id: 2 })
    expect(app.commands.save.task('one').value).toMatchObject({ status: 'done', result: 'saved' })
    expect(app.queries.count.get().value).toBe(1)
    app.dispose()
  })

  it('commits rollback before publishing one failure with the original unexpected error', async () => {
    const state = store()
    let rollbacks = 0
    const failedStates: number[] = []
    const app = defineApp({
      identity: { app: 'unexpected-task' },
      state,
      warn: () => {},
      queries: { count: { schema: number, select: (value: number) => value } },
      commands: {
        save: {
          input,
          errors: errorSchema,
          key: ({ id }) => id,
          apply: () => state.set(1),
          task: () => {
            throw new TypeError('task broke')
          },
          rollback: () => {
            rollbacks++
            state.set(0)
          },
        },
      },
    })
    const unsubscribe = app.subscribe(() => {
      if (app.commands.save.task('one').value?.status === 'failed') failedStates.push(state.get())
    })
    await app.commands.save({ id: 'one' })
    await app.idle()
    expect(rollbacks).toBe(1)
    expect(failedStates).toEqual([0])
    expect(app.commands.save.task('one').value?.error).toEqual({
      tag: 'TaskFailed',
      message: 'task broke',
    })
    unsubscribe()
    app.dispose()
  })

  it('settles an unexpected loader error as a valid Failure instead of leaving Loading', async () => {
    const state = store()
    const detail = asyncQuery(
      input,
      number,
      async () => {
        throw new TypeError('loader broke')
      },
      { errors: errorSchema },
    )
    const app = defineApp({
      identity: { app: 'unexpected-loader' },
      state,
      warn: () => {},
      queries: { detail },
      commands: {},
    })
    expect(app.queries.detail.get({ id: 'one' }).value._tag).toBe('Loading')
    await app.idle()
    const value = app.queries.detail.get({ id: 'one' }).value
    expect(value).toEqual({
      _tag: 'Failure',
      stale: false,
      error: { tag: 'TaskFailed', message: 'loader broke' },
    })
    expect(parseSync(detail.schema, value)).toEqual(value)
    expect(app.queries.tasks.get().value).toHaveLength(1)
    expect(app.queries.tasks.get().value[0]).toMatchObject({
      status: 'failed',
      error: { tag: 'TaskFailed', message: 'loader broke' },
    })
    app.dispose()
  })
})

it('retains each latest keyed outcome and only 100 recent settled tasks', async () => {
  const app = defineApp({
    identity: { app: 'bounded-history' },
    state: store(),
    warn: () => {},
    queries: {},
    commands: { save: { input, key: ({ id }) => id, task: () => 'saved' } },
  })
  await app.commands.save({ id: 'retained' })
  await app.idle()
  for (let index = 0; index < 110; index++) {
    // eslint-disable-next-line no-await-in-loop -- Settle each task before starting another flight for the same key.
    await app.commands.save({ id: 'hot' })
    // eslint-disable-next-line no-await-in-loop -- Exercise completed-history retention rather than single-flight joining.
    await app.idle()
  }
  const before = await app.idle()
  expect(before.tasks).toHaveLength(101)
  expect(before.tasks.find(({ id }) => id === 1)).toMatchObject({ status: 'done' })
  expect(app.commands.save.task('retained').value?.id).toBe(1)
  expect(app.commands.save.task('hot').value?.id).toBe(111)
  await app.commands.save({ id: 'retained' })
  const after = await app.idle()
  expect(after.tasks).toHaveLength(100)
  expect(after.tasks.some(({ id }) => id === 1)).toBe(false)
  expect(app.commands.save.task('retained').value?.id).toBe(112)
  app.dispose()
})

it('never evicts pending work when the settled-task history fills', async () => {
  const release = Promise.withResolvers<string>()
  const app = defineApp({
    identity: { app: 'pending-history' },
    state: store(),
    warn: () => {},
    queries: {},
    commands: {
      save: {
        input,
        key: ({ id }) => id,
        // eslint-disable-next-line overeng/named-args -- Implements the shared positional task callback contract.
        task: (_context, { id }) => (id === 'pending' ? release.promise : 'saved'),
      },
    },
  })
  await app.commands.save({ id: 'pending' })
  for (let index = 0; index < 110; index++) {
    // eslint-disable-next-line no-await-in-loop -- Complete independent flights while one other key remains pending.
    await app.commands.save({ id: 'hot' })
  }
  const history = (await app.control.call('app.tasks')) as { value: Task[] }
  expect(history.value.find(({ id }) => id === 1)).toMatchObject({ status: 'pending' })
  release.resolve('finished')
  await app.idle()
  expect(app.commands.save.task('pending').value).toMatchObject({
    status: 'done',
    result: 'finished',
  })
  app.dispose()
})
