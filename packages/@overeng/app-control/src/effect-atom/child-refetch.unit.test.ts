import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'
import { expect, test } from 'vitest'

import type { AsyncValue, Envelope } from '../index.ts'
import { AppTask, AtomApp } from './index.ts'

type State = { optimistic: string | null }
const Empty = Schema.Struct({})

test.each(['success', 'failure'] as const)(
  'publishes the final child %s and overlay release in one revision',
  async (outcome) => {
    const server = Promise.withResolvers<void>()
    const fresh = Promise.withResolvers<string>()
    const settled = Promise.withResolvers<void>()
    const refetchStarted = Promise.withResolvers<void>()
    let loads = 0
    const remote = AtomApp.asyncQuery(Empty, Schema.String, () =>
      Effect.promise(() => {
        loads++
        if (loads === 1) return Promise.resolve('old')
        refetchStarted.resolve()
        return fresh.promise
      }),
    )
    const app = AtomApp.make('child-refetch', { optimistic: null } as State, () => ({
      queries: {
        remote,
        view: AtomApp.projectedQuery(
          { remote },
          (state: State, { remote }) => state.optimistic ?? remote,
        ),
      },
      commands: {
        save: AtomApp.command(Schema.String, {
          optimistic: (value) => (state: State) => ({ ...state, optimistic: value }),
          task: () =>
            Effect.promise(() => server.promise).pipe(
              Effect.andThen(AppTask.refetch(remote, {})),
              Effect.as('accepted'),
            ),
        }),
      },
    }))
    const frames: Envelope<AsyncValue<string>>[] = []
    let stop = () => {}
    try {
      app.queries.view.get({})
      await app.idle()
      expect(app.queries.view.peek({}).value).toEqual({
        _tag: 'Success',
        stale: false,
        value: 'old',
      })
      stop = app.subscribe(() => {
        frames.push(app.queries.view.peek({}))
        if (app.commands.save.task().value?.status === 'done') settled.resolve()
      })
      await app.commands.save('optimistic')
      server.resolve()
      await Promise.all([settled.promise, refetchStarted.promise])
      expect(app.commands.save.task().value).toMatchObject({ status: 'done', result: 'accepted' })
      expect(app.queries.view.peek({}).value).toEqual({
        _tag: 'Loading',
        stale: true,
        value: 'optimistic',
      })
      expect(await app.control.call('app.query', { name: 'view', input: {} })).toMatchObject({
        value: { _tag: 'Loading', stale: true, value: 'optimistic' },
      })
      expect(frames.every(({ value }) => 'value' in value && value.value === 'optimistic')).toBe(
        true,
      )
      const before = frames.length
      const idle = app.idle(['view'])
      if (outcome === 'success') fresh.resolve('confirmed')
      else fresh.reject(new Error('refetch unavailable'))
      await idle
      const expected =
        outcome === 'success'
          ? { _tag: 'Success', stale: false, value: 'confirmed' }
          : {
              _tag: 'Failure',
              stale: true,
              value: 'old',
              error: { tag: 'TaskFailed', message: 'refetch unavailable' },
            }
      // Not even a transient fresh-cache frame with the overlay, or an old-cache frame without it.
      expect(frames.slice(before)).toEqual([
        { revision: frames[before]!.revision, value: expected },
      ])
      expect(app.commands.save.task().value).toMatchObject({ status: 'done', result: 'accepted' })
      expect(app.commands.save.task().value?.error).toBeUndefined()
    } finally {
      server.resolve()
      fresh.resolve('cleanup')
      await app.idle()
      stop()
      app.dispose()
    }
  },
)

test('refetchActive child ownership waits for every active key, including a superseded explicit refetch', async () => {
  const server = Promise.withResolvers<void>()
  const left = Promise.withResolvers<string>()
  const right = Promise.withResolvers<string>()
  const settled = Promise.withResolvers<void>()
  const leftLanded = Promise.withResolvers<void>()
  const refetchesStarted = Promise.withResolvers<void>()
  const loads = { left: 0, right: 0 }
  const Input = Schema.Struct({ slot: Schema.Literals(['left', 'right']) })
  const remote = AtomApp.asyncQuery(Input, Schema.String, ({ slot }) =>
    Effect.promise(() => {
      loads[slot]++
      if (loads.left === 3 && loads.right === 2) refetchesStarted.resolve()
      return loads[slot] === 1
        ? Promise.resolve(`${slot}-old`)
        : slot === 'left'
          ? left.promise
          : right.promise
    }),
  )
  const app = AtomApp.make('active-children', { optimistic: null } as State, () => ({
    queries: {
      remote,
      view: AtomApp.projectedQuery(
        { remote },
        (state: State, { remote }) => state.optimistic ?? remote,
      ),
    },
    commands: {
      save: AtomApp.command(Schema.String, {
        optimistic: (value) => (state: State) => ({ ...state, optimistic: value }),
        task: () =>
          Effect.promise(() => server.promise).pipe(
            Effect.andThen(AppTask.refetch(remote, { slot: 'left' })),
            Effect.andThen(AppTask.refetchActive()),
          ),
      }),
    },
  }))
  const stopLeft = app.queries.view.subscribe(() => {}, { slot: 'left' })
  const stopRight = app.queries.view.subscribe(() => {}, { slot: 'right' })
  const stop = app.subscribe(() => {
    if (app.commands.save.task().value?.status === 'done') settled.resolve()
    const value = app.queries.remote.peek({ slot: 'left' }).value
    if (value._tag === 'Success' && value.value === 'left-new') leftLanded.resolve()
  })
  try {
    await app.idle()
    await app.commands.save('optimistic')
    server.resolve()
    await Promise.all([settled.promise, refetchesStarted.promise])
    expect(loads).toEqual({ left: 3, right: 2 })
    left.resolve('left-new')
    await leftLanded.promise
    expect(app.queries.view.peek({ slot: 'left' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 'optimistic',
    })
    expect(app.queries.view.peek({ slot: 'right' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: 'optimistic',
    })
    right.resolve('right-new')
    await app.idle()
    const frame = app.peekSnapshot([
      { name: 'view', input: { slot: 'left' } },
      { name: 'view', input: { slot: 'right' } },
    ])
    expect(frame.queries.map(({ value }) => value)).toEqual([
      { _tag: 'Success', stale: false, value: 'left-new' },
      { _tag: 'Success', stale: false, value: 'right-new' },
    ])
  } finally {
    server.resolve()
    left.resolve('cleanup')
    right.resolve('cleanup')
    await app.idle()
    stop()
    stopLeft()
    stopRight()
    app.dispose()
  }
})

test('commit acknowledges in its write revision while update keeps progress separate from the overlay', async () => {
  type State = { values: readonly string[]; progress: number }
  const initial: State = { values: [], progress: 0 }
  const server = Promise.withResolvers<void>()
  const acknowledged = Promise.withResolvers<void>()
  const finish = Promise.withResolvers<void>()
  const app = AtomApp.make('authoritative-commit', initial, ({ state, commit, update }) => ({
    queries: {
      values: Atom.make((get) => get(state).values).pipe(
        AtomApp.query(Schema.Array(Schema.String)),
      ),
      progress: Atom.make((get) => get(state).progress).pipe(AtomApp.query(Schema.Finite)),
    },
    commands: {
      save: AtomApp.command(Schema.String, {
        optimistic: (value) => (state: State) => ({ ...state, values: [...state.values, value] }),
        task: (value) =>
          Effect.gen(function* () {
            yield* Effect.promise(() => server.promise)
            yield* update((state) => ({ ...state, progress: 1 }))
            yield* commit((state) => ({ ...state, values: [...state.values, value] }))
            acknowledged.resolve()
            yield* Effect.promise(() => finish.promise)
          }),
      }),
    },
  }))
  const frames: { values: readonly string[]; progress: number }[] = []
  const stop = app.subscribe(() =>
    frames.push({
      values: app.queries.values.get().value,
      progress: app.queries.progress.get().value,
    }),
  )
  try {
    await app.commands.save('a')
    server.resolve()
    await acknowledged.promise
    expect(app.commands.save.task().value?.status).toBe('pending')
    expect(frames).toEqual([
      { values: ['a'], progress: 0 },
      { values: ['a'], progress: 1 },
      { values: ['a'], progress: 1 },
    ])
    finish.resolve()
    await app.idle()
    expect(app.queries.values.get().value).toEqual(['a'])
  } finally {
    server.resolve()
    finish.resolve()
    await app.idle()
    stop()
    app.dispose()
  }
})
