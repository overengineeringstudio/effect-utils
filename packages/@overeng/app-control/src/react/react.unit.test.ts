import { expect, test, vi } from 'vitest'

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

test('non-overlay tasks commit their action; task-internal synchronous commits batch with it; completion commits separately', async () => {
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

test('single-flight joins identical pending input and rolls back committed actions before publishing structured failure', async () => {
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
        errors: Rejected,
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
    const duplicate = await app.commands.save({ id: 'one', value: 10 })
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

type Draft = { readonly count: number; readonly label: string }
type DraftAction = { type: 'add'; amount: number } | { type: 'rename'; label: string }
const drafts = {
  name: 'drafts',
  initial: { count: 0, label: 'initial' } as Draft,
  reduce: (state: Draft, action: DraftAction): Draft =>
    action.type === 'add'
      ? { ...state, count: state.count + action.amount }
      : { ...state, label: action.label },
  queries: {
    count: [S.Finite, (state: Draft) => state.count],
    label: [S.String, (state: Draft) => state.label],
  },
  commands: { add: { amount: S.Finite }, rename: { label: S.String } },
  warn: () => {},
} as const
const relabel =
  (input: { readonly label: string }) =>
  (state: Draft): Draft => ({ ...state, label: input.label })

test('optimistic overlays stay out of committed state, rebase over commits and drop on success', async () => {
  const gate = Promise.withResolvers<void>()
  const seen: Draft[] = []
  const app = reducerApp({
    ...drafts,
    tasks: {
      rename: {
        optimistic: relabel,
        run: async (input, ctx) => {
          seen.push(ctx.get())
          await gate.promise
          seen.push(ctx.get())
          ctx.commit({ type: 'rename', label: `${input.label}!` })
          return 'saved'
        },
      },
    },
  })
  try {
    await app.commands.rename({ label: 'draft' })
    expect(app.queries.label.get().value).toBe('draft')
    expect(app.commands.rename.task().value).toMatchObject({ status: 'pending' })
    await app.commands.add({ amount: 2 })
    // The pending overlay is rebased over the newly committed base state.
    expect(app.queries.count.get().value).toBe(2)
    expect(app.queries.label.get().value).toBe('draft')
    gate.resolve()
    await app.idle()
    // Only the confirmed commit remains; the intent action was never committed.
    expect(seen).toEqual([
      { count: 0, label: 'initial' },
      { count: 2, label: 'initial' },
    ])
    expect(app.queries.label.get().value).toBe('draft!')
    expect(app.queries.count.get().value).toBe(2)
    expect(app.commands.rename.task().value).toMatchObject({ status: 'done', result: 'saved' })
  } finally {
    gate.resolve()
    await app.idle()
    app.dispose()
  }
})

test('failed overlays drop without rollback; app errors are the default and task errors override', async () => {
  const gate = Promise.withResolvers<void>()
  const Rejected = S.TaggedStruct('Rejected', { message: S.String })
  const Conflict = S.TaggedStruct('Conflict', { message: S.String, current: S.Finite })
  const rejected = { _tag: 'Rejected' as const, message: 'Rejected by server' }
  const conflict = { _tag: 'Conflict' as const, message: 'Stale count', current: 3 }
  const app = reducerApp({
    ...drafts,
    errors: Rejected,
    tasks: {
      rename: {
        optimistic: relabel,
        run: async () => {
          await gate.promise
          throw rejected
        },
      },
      add: {
        run: async () => {
          throw conflict
        },
        errors: Conflict,
      },
    },
  })
  try {
    await app.commands.rename({ label: 'draft' })
    await app.commands.add({ amount: 3 })
    expect(app.queries.label.get().value).toBe('draft')
    expect(app.queries.count.get().value).toBe(3)
    gate.resolve()
    await app.idle()
    expect(app.queries.label.get().value).toBe('initial')
    // Non-overlay mode keeps its committed action; failure has no implicit rollback.
    expect(app.queries.count.get().value).toBe(3)
    expect(app.commands.rename.task().value).toMatchObject({
      status: 'failed',
      error: { tag: 'Rejected', message: rejected.message, data: rejected },
    })
    expect(app.commands.add.task().value).toMatchObject({
      status: 'failed',
      error: { tag: 'Conflict', message: conflict.message, data: conflict },
    })
  } finally {
    gate.resolve()
    await app.idle()
    app.dispose()
  }
})

test('changed keyed intent stacks its overlay and queues the later work', async () => {
  const gates: Record<string, PromiseWithResolvers<void>> = {
    a: Promise.withResolvers<void>(),
    b: Promise.withResolvers<void>(),
  }
  const runs: string[] = []
  const app = reducerApp({
    ...drafts,
    tasks: {
      rename: {
        optimistic: relabel,
        key: () => 'draft',
        run: async (input, ctx) => {
          runs.push(input.label)
          await gates[input.label]!.promise
          if (input.label === 'b') throw new Error('offline')
          ctx.commit({ type: 'rename', label: input.label })
        },
      },
    },
  })
  const pending = () =>
    app.queries.tasks
      .get()
      .value.filter((task) => task.command === 'rename' && task.status === 'pending')
  try {
    const first = await app.commands.rename({ label: 'a' })
    const joined = await app.commands.rename({ label: 'a' })
    expect(joined.result).toEqual(first.result)
    const queued = await app.commands.rename({ label: 'b' })
    expect(queued.result).not.toEqual(first.result)
    // The later intent is visible while queued behind the in-flight task.
    expect(app.queries.label.get().value).toBe('b')
    expect(pending()).toHaveLength(2)
    await vi.waitFor(() => expect(runs).toEqual(['a']))
    gates.a!.resolve()
    await vi.waitFor(() => expect(runs).toEqual(['a', 'b']))
    expect(pending()).toHaveLength(1)
    expect(app.queries.label.get().value).toBe('b')
    gates.b!.resolve()
    await app.idle()
    expect(app.queries.label.get().value).toBe('a')
    expect(pending()).toHaveLength(0)
  } finally {
    for (const gate of Object.values(gates)) gate.resolve()
    await app.idle()
    app.dispose()
  }
})

test('task context forwards the idempotency key across identical failed retries only', async () => {
  const keys: string[] = []
  let fail = true
  const app = reducerApp({
    ...drafts,
    tasks: {
      rename: {
        optimistic: relabel,
        key: () => 'draft',
        run: async (_input, ctx) => {
          keys.push(ctx.idempotencyKey)
          if (fail === true) throw new Error('offline')
        },
      },
    },
  })
  const attempt = async (label: string) => {
    await app.commands.rename({ label })
    await app.idle()
    return app.commands.rename.task('draft').value
  }
  try {
    const failed = await attempt('draft')
    expect(typeof keys[0]).toBe('string')
    expect(keys[0]).not.toBe('')
    expect(failed).toMatchObject({ status: 'failed', idempotencyKey: keys[0] })
    await attempt('draft')
    fail = false
    const saved = await attempt('draft')
    expect(saved).toMatchObject({ status: 'done', idempotencyKey: keys[0] })
    await attempt('draft')
    fail = true
    await attempt('changed')
    expect(keys[1]).toBe(keys[0])
    expect(keys[2]).toBe(keys[0])
    expect(keys[3]).not.toBe(keys[0])
    expect(keys[4]).not.toBe(keys[0])
    expect(keys[4]).not.toBe(keys[3])
    // Settled overlays never reach the committed base state.
    expect(app.queries.label.get().value).toBe('initial')
  } finally {
    await app.idle()
    app.dispose()
  }
})
