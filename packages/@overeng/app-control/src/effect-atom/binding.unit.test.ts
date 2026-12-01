import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'
import { expect, expectTypeOf, test } from 'vitest'

import type { Envelope, Task, TasksQuery } from '../app.ts'
import { AppTask, AtomApp, TaskRef, useQuery } from './index.ts'

const Empty = Schema.Struct({})
const Input = Schema.Struct({ id: Schema.String, value: Schema.Finite })
type State = { value: number }

test('the all-tasks read binding infers an array without a query input', () => {
  const useAllTasks = (query: TasksQuery) => useQuery(query)
  expectTypeOf(useAllTasks).returns.toEqualTypeOf<Envelope<readonly Task[]>>()
})

test('task commands infer names, single-flight before apply, and roll back before structured failure', async () => {
  const gate = Promise.withResolvers<void>()
  const Rejected = Schema.TaggedStruct('Rejected', {
    message: Schema.String,
    id: Schema.String,
  })
  const error = { _tag: 'Rejected' as const, message: 'Rejected by server', id: 'one' }
  const app = AtomApp.make('binding-task', { value: 0 }, ({ state, update }) => ({
    queries: {
      value: Atom.make((get) => get(state).value).pipe(
        AtomApp.query(Schema.Finite, { description: 'Value.' }),
      ),
    },
    commands: {
      save: AtomApp.command(Input, {
        description: 'Save a value.',
        apply: (input) => update(() => ({ value: input.value })),
        task: () => Effect.promise(() => gate.promise).pipe(Effect.andThen(Effect.fail(error))),
        rollback: (_input, before: State) => update(() => before),
        key: (input) => ({ id: input.id }),
        error: Rejected,
      }),
    },
  }))
  const frames: { value: number; status: string | undefined }[] = []
  const stop = app.queries.value.subscribe(() =>
    frames.push({
      value: app.queries.value.get().value,
      status: app.commands.save.task({ id: 'one' }).value?.status,
    }),
  )
  try {
    const first = await app.commands.save({ id: 'one', value: 10 })
    const second = await app.commands.save({ id: 'one', value: 20 })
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
    expect(app.queries.value.get().value).toBe(0)
    expect(frames.some((frame) => frame.value === 0 && frame.status === 'pending')).toBe(true)
  } finally {
    stop()
    gate.resolve()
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
        apply: () => Effect.void,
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
