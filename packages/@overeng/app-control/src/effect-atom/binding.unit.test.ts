import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'
import { expect, expectTypeOf, test } from 'vitest'

import type { Envelope, Task, TasksQuery } from '../app.ts'
import { AppTask, AtomApp, TaskRef, useQuery, type TaskContext } from './index.ts'

const Empty = Schema.Struct({})
const Input = Schema.Struct({ id: Schema.String, value: Schema.Finite })
type State = { value: number; rejected: readonly string[] }

test('the all-tasks read binding infers an array without a query input', () => {
  const useAllTasks = (query: TasksQuery) => useQuery(query)
  expectTypeOf(useAllTasks).returns.toEqualTypeOf<Envelope<readonly Task[]>>()
})

test('task commands join identical pending input and keep rollback as an explicit side-effect escape hatch', async () => {
  const gate = Promise.withResolvers<void>()
  const Rejected = Schema.TaggedStruct('Rejected', {
    message: Schema.String,
    id: Schema.String,
  })
  const error = { _tag: 'Rejected' as const, message: 'Rejected by server', id: 'one' }
  const initial: State = { value: 0, rejected: [] }
  const app = AtomApp.make('binding-task', initial, ({ state, commit }) => ({
    queries: {
      value: Atom.make((get) => get(state).value).pipe(
        AtomApp.query(Schema.Finite, { description: 'Value.' }),
      ),
      rejected: Atom.make((get) => get(state).rejected).pipe(
        AtomApp.query(Schema.Array(Schema.String), { description: 'Rejected ids.' }),
      ),
    },
    commands: {
      save: AtomApp.command(Input, {
        description: 'Save a value.',
        optimistic:
          (input) =>
          (s: State): State => ({ ...s, value: input.value }),
        task: () => Effect.promise(() => gate.promise).pipe(Effect.andThen(Effect.fail(error))),
        rollback: (input) => commit((s) => ({ ...s, rejected: [...s.rejected, input.id] })),
        key: (input) => ({ id: input.id }),
        errors: Rejected,
      }),
    },
  }))
  const frames: { rejected: number; status: string | undefined }[] = []
  const stop = app.queries.rejected.subscribe(() =>
    frames.push({
      rejected: app.queries.rejected.get().value.length,
      status: app.commands.save.task({ id: 'one' }).value?.status,
    }),
  )
  try {
    const first = await app.commands.save({ id: 'one', value: 10 })
    const second = await app.commands.save({ id: 'one', value: 10 })
    expect(first.result).toEqual({ id: 1, name: 'save' })
    expect(second.result).toEqual(first.result)
    expect(app.queries.value.get().value).toBe(10)
    expect(app.commands.save.task({ id: 'one' }).value).toMatchObject({
      command: 'save',
      key: { id: 'one' },
      status: 'pending',
    })
    gate.resolve()
    await app.idle()
    expect(app.commands.save.task({ id: 'one' }).value).toMatchObject({
      status: 'failed',
      error: { tag: 'Rejected', message: error.message, data: error },
    })
    // The overlay is gone without rollback touching value; rollback only records its side effect.
    expect(app.queries.value.get().value).toBe(0)
    expect(app.queries.rejected.get().value).toEqual(['one'])
    expect(frames.some((frame) => frame.rejected === 1 && frame.status === 'pending')).toBe(true)
  } finally {
    stop()
    gate.resolve()
    await app.close()
  }
})

test('optimistic overlays reach UI and agent sync queries and rebase over base commits until settled', async () => {
  type Items = { items: readonly string[]; count: number }
  const gate = Promise.withResolvers<void>()
  const contexts: TaskContext<Items>[] = []
  const add =
    ({ id }: { id: string }) =>
    (s: Items): Items => ({ ...s, items: [...s.items, id] })
  const initial: Items = { items: [], count: 0 }
  const app = AtomApp.make('binding-overlay', initial, ({ state, commit }) => ({
    queries: {
      items: Atom.make((get) => get(state).items).pipe(
        AtomApp.query(Schema.Array(Schema.String), { description: 'Items.' }),
      ),
      count: Atom.make((get) => get(state).count).pipe(
        AtomApp.query(Schema.Finite, { description: 'Count.' }),
      ),
    },
    commands: {
      add: AtomApp.command(Schema.Struct({ id: Schema.String }), {
        description: 'Add an item remotely.',
        key: (input) => input.id,
        optimistic: add,
        task: (input, ctx) =>
          Effect.sync(() => contexts.push(ctx)).pipe(
            Effect.andThen(Effect.promise(() => gate.promise)),
            Effect.andThen(input.id === 'fail' ? Effect.fail('Rejected') : commit(add(input))),
          ),
      }),
      bump: AtomApp.command(Empty, () => commit((s) => ({ ...s, count: s.count + 1 })), {
        description: 'Commit a local count.',
      }),
    },
  }))
  const frames: (readonly string[])[] = []
  const stop = app.queries.items.subscribe(() => frames.push(app.queries.items.get().value))
  try {
    await app.commands.add({ id: 'kept' })
    await app.commands.add({ id: 'fail' })
    expect(frames).toContainEqual(['kept'])
    expect(frames.at(-1)).toEqual(['kept', 'fail'])
    expect(app.snapshot(['items']).queries[0]?.value).toEqual(['kept', 'fail'])
    await app.commands.bump({})
    expect(app.snapshot(['items', 'count']).queries.map((entry) => entry.value)).toEqual([
      ['kept', 'fail'],
      1,
    ])
    gate.resolve()
    await app.idle()
    expect(app.commands.add.task('kept').value?.status).toBe('done')
    expect(app.commands.add.task('fail').value?.status).toBe('failed')
    expect(app.snapshot(['items', 'count']).queries.map((entry) => entry.value)).toEqual([
      ['kept'],
      1,
    ])
    // Tasks receive the core task context itself, carrying each task's own idempotency key.
    expect(contexts.map((ctx) => ctx.idempotencyKey)).toEqual([
      app.commands.add.task('kept').value?.idempotencyKey,
      app.commands.add.task('fail').value?.idempotencyKey,
    ])
    expect(contexts.every((ctx) => typeof ctx.idempotencyKey === 'string')).toBe(true)
    expect(new Set(contexts.map((ctx) => ctx.idempotencyKey)).size).toBe(2)
  } finally {
    stop()
    gate.resolve()
    await app.close()
  }
})

test('app-level errors are the default and per-command errors override them', async () => {
  const AppError = Schema.TaggedStruct('AppError', { message: Schema.String })
  const Override = Schema.TaggedStruct('Override', { message: Schema.String })
  const appError = { _tag: 'AppError' as const, message: 'app' }
  const override = { _tag: 'Override' as const, message: 'own' }
  const app = AtomApp.make('binding-errors', {}, () => ({
    queries: {},
    commands: {
      fallback: AtomApp.command(Empty, () => Effect.fail(appError), { description: 'Fallback.' }),
      fallbackTask: AtomApp.command(Empty, {
        description: 'Fallback task.',
        task: () => Effect.fail(appError),
      }),
      override: AtomApp.command(Empty, {
        description: 'Override task.',
        task: () => Effect.fail(override),
        errors: Override,
      }),
      mismatch: AtomApp.command(Empty, () => Effect.fail(appError), {
        description: 'Undeclared under override.',
        errors: Override,
      }),
    },
    errors: AppError,
  }))
  try {
    await expect(app.commands.fallback({})).rejects.toMatchObject({
      tag: 'CommandFailed',
      data: { tag: 'AppError', message: 'app', data: appError },
    })
    await expect(app.commands.mismatch({})).rejects.toMatchObject({
      tag: 'CommandFailed',
      data: { tag: 'TaskFailed', message: 'app' },
    })
    await app.commands.fallbackTask({})
    await app.commands.override({})
    await app.idle()
    expect(app.commands.fallbackTask.task().value).toMatchObject({
      status: 'failed',
      error: { tag: 'AppError', message: 'app', data: appError },
    })
    expect(app.commands.override.task().value).toMatchObject({
      status: 'failed',
      error: { tag: 'Override', message: 'own', data: override },
    })
  } finally {
    await app.close()
  }
})

test('task writes commit through the app state owner and unnamed explicit tasks inherit the command name', async () => {
  const gate = Promise.withResolvers<void>()
  const app = AtomApp.make('binding-commit', { value: 0 }, ({ state, commit }) => ({
    queries: {
      value: Atom.make((get) => get(state).value).pipe(
        AtomApp.query(Schema.Finite, { description: 'Value.' }),
      ),
    },
    commands: {
      save: AtomApp.command(Input, {
        description: 'Save a value.',
        task: (input) =>
          Effect.promise(() => gate.promise).pipe(
            Effect.andThen(commit(() => ({ value: input.value }))),
          ),
      }),
      background: AtomApp.command(Empty, () => AppTask.start(Effect.void), {
        description: 'Start background work.',
        output: TaskRef,
      }),
    },
  }))
  try {
    await app.commands.save({ id: 'one', value: 42 })
    gate.resolve()
    await app.idle()
    expect(app.queries.value.get().value).toBe(42)
    expect(app.commands.save.task().value?.status).toBe('done')
    expect((await app.commands.background({})).result).toMatchObject({ name: 'background' })
    await app.idle()
  } finally {
    gate.resolve()
    await app.close()
  }
})

test('reusing an Effect query descriptor keeps loader scopes isolated per app', async () => {
  const started = Promise.withResolvers<void>()
  const released: number[] = []
  let runs = 0
  const detail = AtomApp.asyncQuery(
    Empty,
    Schema.String,
    () =>
      Effect.gen(function* () {
        const id = ++runs
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            released.push(id)
          }),
        )
        if (runs === 2) started.resolve()
        return yield* Effect.never
      }),
    { description: 'Detail.', refetch: 'refetchDetail' },
  )
  const create = () =>
    AtomApp.make('binding-shared-query', {}, () => ({ queries: { detail }, commands: {} }))
  const first = create()
  const second = create()
  try {
    expect(first.queries.detail.get({}).value._tag).toBe('Loading')
    expect(second.queries.detail.get({}).value._tag).toBe('Loading')
    await started.promise
    await first.close()
    await first.idle()
    expect(released).toEqual([1])
    expect(second.queries.detail.get({}).value._tag).toBe('Loading')
  } finally {
    await first.close()
    await second.close()
  }
  expect(released).toEqual([1, 2])
})

test('canonical async and projected options retain inputs in atomic snapshot selections', async () => {
  const Id = Schema.Struct({ id: Schema.String })
  const detail = AtomApp.asyncQuery(Id, Schema.String, (input) => Effect.succeed(input.id), {
    description: 'Detail.',
    refetch: 'refetchDetail',
  })
  const app = AtomApp.make('binding-projection', { value: 7 }, () => ({
    queries: {
      detail,
      decorated: AtomApp.projectedQuery(
        { detail },
        (state: State, values, input) => `${input.id}:${values.detail}:${state.value}`,
        { description: 'Decorated detail.' },
      ),
    },
    commands: {},
  }))
  try {
    const selections = [
      { name: 'detail', input: { id: 'one' } },
      { name: 'decorated', input: { id: 'two' } },
    ]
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
        value: { _tag: 'Success', stale: false, value: 'two:two:7' },
      },
    ])
    expect((await app.commands.refetchDetail({ id: 'one' })).result).toMatchObject({
      name: 'detail.fetch',
    })
    await app.idle()
  } finally {
    await app.close()
  }
})
