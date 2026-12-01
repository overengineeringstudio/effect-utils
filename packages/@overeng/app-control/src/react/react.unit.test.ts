import { expect, test } from 'vitest'

import { asyncQuery, projectedQuery, reducerApp, S } from './index.ts'

const reduce = (state: number, action: { type: 'add'; amount: number } | { type: 'noop' }) =>
  action.type === 'add' ? state + action.amount : state
const queries = {
  value: [S.Finite, (state: number) => state],
  doubled: [S.Finite, (state: number) => state * 2],
} as const
const options = {
  name: 'counter',
  initial: 0,
  reduce,
  queries,
  commands: { add: { amount: S.Finite }, noop: {} },
  warn: () => {},
}

test('callable handles publish atomic snapshot arrays, including no-op commands', async () => {
  const app = reducerApp(options)
  const revisions: number[] = []
  const stop = app.subscribe(() => revisions.push(app.snapshot().revision))
  try {
    const receipt = await app.commands.add({ amount: 2 }, { returnQueries: ['value', 'doubled'] })
    expect(receipt).toMatchObject({
      revision: 1,
      queries: [
        { name: 'value', input: {}, value: 2 },
        { name: 'doubled', input: {}, value: 4 },
      ],
    })
    expect(app.snapshot()).toEqual({ revision: 1, queries: receipt.queries })
    expect(app.queries.value.get()).toEqual({ value: 2, revision: 1 })
    expect(app.queries.doubled.get()).toEqual({ value: 4, revision: 1 })
    await app.commands.noop({})
    expect(app.snapshot().revision).toBe(2)
    expect(revisions).toEqual([1, 2])
    await expect(
      app.control.call('app.invoke', { name: 'add', input: { amount: 'bad' } }),
    ).rejects.toMatchObject({ tag: 'InvalidInput' })
    expect(app.snapshot().revision).toBe(2)
  } finally {
    stop()
    app.dispose()
  }
})

test('async caches reuse pending work and app registries stay independent', async () => {
  const gate = Promise.withResolvers<string>()
  let calls = 0
  const detail = asyncQuery(
    S.Struct({ id: S.String }),
    S.String,
    async () => {
      calls++
      return gate.promise
    },
    { description: 'Test detail.' },
  )
  const app = reducerApp({ ...options, queries: { ...queries, detail } })
  const other = reducerApp(options)
  try {
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({ _tag: 'Loading', stale: false })
    app.queries.detail.get({ id: 'a' })
    expect(calls).toBe(1)
    await app.commands.add({ amount: 2 })
    expect(other.queries.value.get().value).toBe(0)
    gate.resolve('server')
    await app.idle()
    expect(app.queries.detail.get({ id: 'a' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 'server',
    })
    expect(app.snapshot().queries.map((entry) => entry.name)).not.toContain('detail')
    expect(app.control.describe().ops.find((op) => op.name === 'detail')).toMatchObject({
      description: 'Test detail.',
    })
  } finally {
    gate.resolve('server')
    await app.idle()
    app.dispose()
    other.dispose()
  }
})

test('projections infer private source inputs and overlay one committed frame', async () => {
  const gate = Promise.withResolvers<number>()
  let calls = 0
  const source = asyncQuery(
    S.Struct({ id: S.String }),
    S.Finite,
    async () => {
      calls++
      return gate.promise
    },
    { description: 'Private source.' },
  )
  const rendered = projectedQuery(
    { source },
    (state: number, values, input) => state + values.source + input.id.length,
    { description: 'Rendered projection.' },
  )
  const app = reducerApp({ ...options, queries: { ...queries, rendered } })
  try {
    expect(app.queries.rendered.get({ id: 'x' }).value).toEqual({ _tag: 'Loading', stale: false })
    app.queries.rendered.get({ id: 'x' })
    expect(calls).toBe(1)
    gate.resolve(10)
    await app.idle()
    const receipt = await app.commands.add({ amount: 2 })
    expect(app.queries.rendered.get({ id: 'x' })).toEqual({
      revision: receipt.revision,
      value: { _tag: 'Success', stale: false, value: 13 },
    })
    expect(app.snapshot().queries.map((entry) => entry.name)).not.toContain('rendered')
    expect(app.control.describe().ops.find((op) => op.name === 'rendered')).toMatchObject({
      description: 'Rendered projection.',
    })
  } finally {
    gate.resolve(10)
    await app.idle()
    app.dispose()
  }
})

test('canonical source options generate refetch commands and preserve selected snapshot inputs', async () => {
  const detail = asyncQuery(S.Struct({ id: S.String }), S.String, async (input) => input.id, {
    description: 'Detail.',
    refetch: 'refetchDetail',
  })
  const decorated = projectedQuery(
    { detail },
    (state: number, values, input) => `${input.id}:${values.detail}:${state}`,
    { value: S.String, description: 'Decorated detail.' },
  )
  const app = reducerApp({ ...options, queries: { ...queries, detail, decorated } })
  const selections = [
    { name: 'detail', input: { id: 'one' } },
    { name: 'decorated', input: { id: 'two' } },
  ]
  try {
    app.snapshot(selections)
    await app.idle()
    expect(app.snapshot(selections).queries).toEqual([
      {
        name: 'detail',
        input: { id: 'one' },
        value: { _tag: 'Success', stale: false, value: 'one' },
      },
      {
        name: 'decorated',
        input: { id: 'two' },
        value: { _tag: 'Success', stale: false, value: 'two:two:0' },
      },
    ])
    expect((await app.commands.refetchDetail({ id: 'one' })).result).toMatchObject({
      name: 'detail.fetch',
    })
    await app.idle()
    expect(app.queries.tasks.get().value).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ name: 'detail.fetch', status: 'done', result: 'one' }),
      ]),
    )
  } finally {
    await app.idle()
    app.dispose()
  }
})

test('task-internal synchronous commits batch with optimistic apply; completion commits separately', async () => {
  const gate = Promise.withResolvers<void>()
  const app = reducerApp({
    ...options,
    tasks: {
      add: {
        run: async (input, ctx) => {
          expect(input.amount).toBe(1)
          expect(ctx.previous).toBe(0)
          ctx.commit({ type: 'add', amount: 10 })
          ctx.commit({ type: 'add', amount: 20 })
          await gate.promise
          ctx.commit({ type: 'add', amount: 30 })
          return 'saved'
        },
      },
    },
  })
  try {
    const receipt = await app.commands.add({ amount: 1 })
    expect(receipt.result).toEqual({ id: 1, name: 'add' })
    expect(receipt.revision).toBe(1)
    expect(app.queries.value.get()).toEqual({ value: 31, revision: 1 })
    expect(app.commands.add.task().value).toMatchObject({ status: 'pending', command: 'add' })
    gate.resolve()
    const idle = await app.idle()
    expect(app.queries.value.get().value).toBe(61)
    expect(app.commands.add.task().value).toMatchObject({ status: 'done', result: 'saved' })
    expect(app.queries.tasks.get().value).toEqual([
      expect.objectContaining({ name: 'add', status: 'done', result: 'saved' }),
    ])
    expect(idle.tasks).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ name: 'add', status: 'done', result: 'saved' }),
      ]),
    )
  } finally {
    gate.resolve()
    await app.idle()
    app.dispose()
  }
})

test('single-flight rejects duplicate optimistic applies and rolls back before publishing structured failure', async () => {
  const gate = Promise.withResolvers<void>()
  const Rejected = S.TaggedStruct('Rejected', { message: S.String, id: S.String })
  const rejected = { _tag: 'Rejected' as const, message: 'Rejected by server', id: 'one' }
  const rollbacks: number[] = []
  let runs = 0
  const app = reducerApp({
    name: 'rollback',
    initial: 0,
    reduce: (state: number, action: { type: 'save'; id: string; value: number }) => action.value,
    queries,
    commands: { save: { id: S.String, value: S.Finite } },
    tasks: {
      save: {
        run: async () => {
          runs++
          await gate.promise
          throw rejected
        },
        rollback: (input, before, error): { type: 'save'; id: string; value: number } => {
          expect(error).toEqual({ tag: 'Rejected', message: rejected.message, data: rejected })
          rollbacks.push(before)
          return { type: 'save', id: input.id, value: before }
        },
        key: (input) => ({ id: input.id }),
        error: Rejected,
      },
    },
    warn: () => {},
  })
  const frames: { value: number; status: string | undefined }[] = []
  const stop = app.subscribe(() =>
    frames.push({
      value: app.queries.value.get().value,
      status: app.commands.save.task({ id: 'one' }).value?.status,
    }),
  )
  try {
    const first = await app.commands.save({ id: 'one', value: 10 })
    const duplicate = await app.commands.save({ id: 'one', value: 20 })
    expect(duplicate.result).toEqual(first.result)
    expect(runs).toBe(1)
    expect(app.queries.value.get().value).toBe(10)
    expect(app.commands.save.task({ id: 'one' }).value).toMatchObject({
      name: 'save',
      command: 'save',
      key: { id: 'one' },
      status: 'pending',
    })
    gate.resolve()
    const idle = await app.idle()
    expect(rollbacks).toEqual([0])
    expect(app.queries.value.get().value).toBe(0)
    expect(frames.some((frame) => frame.value === 0 && frame.status === 'pending')).toBe(true)
    expect(app.commands.save.task({ id: 'one' }).value).toMatchObject({
      status: 'failed',
      error: { tag: 'Rejected', message: rejected.message, data: rejected },
    })
    expect(app.queries.tasks.get().value).toEqual([
      expect.objectContaining({
        command: 'save',
        status: 'failed',
        error: { data: rejected, tag: 'Rejected', message: rejected.message },
      }),
    ])
    expect(idle.tasks).toHaveLength(1)
    const retry = await app.commands.save({ id: 'one', value: 30 })
    expect(retry.result).not.toEqual(first.result)
    await app.idle()
    expect(runs).toBe(2)
    expect(app.queries.value.get().value).toBe(0)
  } finally {
    stop()
    gate.resolve()
    await app.idle()
    app.dispose()
  }
})
