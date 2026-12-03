import { expect, test } from 'vitest'

import { defineApp, type Task } from './app.ts'
import { asyncQuery, projectedQuery, type AsyncValue } from './async.ts'
import { documentSchema, parseSync, TaskRef } from './schema.ts'

const Values = documentSchema<readonly string[]>({ type: 'array', items: { type: 'string' } })
const Slot = documentSchema<{ slot: string }>({
  type: 'object',
  additionalProperties: false,
  properties: { slot: { type: 'string' } },
  required: ['slot'],
})
type State = Readonly<Record<string, readonly string[]>>
const StateSchema = documentSchema<State>({
  type: 'object',
  additionalProperties: { type: 'array', items: { type: 'string' } },
})
const Save = documentSchema<{ key?: string; value: string; slots: string[]; hold: boolean }>({
  type: 'object',
  additionalProperties: false,
  properties: {
    key: { type: 'string' },
    value: { type: 'string' },
    slots: { type: 'array', items: { type: 'string' } },
    hold: { type: 'boolean' },
  },
  required: ['value', 'slots', 'hold'],
})

const fixture = () => {
  const initial: State = {}
  const server = new Map<string, readonly string[]>()
  const calls: Array<{ slot: string; gate: PromiseWithResolvers<void> }> = []
  const finishes = new Map<string, PromiseWithResolvers<void>>()
  const children = new Map<string, TaskRef[]>()
  const remote = asyncQuery(Slot, Values, ({ slot }) => {
    const gate = Promise.withResolvers<void>()
    const value = server.get(slot) ?? []
    calls.push({ slot, gate })
    return gate.promise.then(() => value)
  })
  const app = defineApp({
    identity: { app: 'publication-regression' },
    warn: () => {},
    // The test port is immutable; only overlays change its visible projection.
    state: { get: (): State => initial, subscribeCommits: () => () => {} },
    queries: {
      remote,
      view: projectedQuery({ remote }, (state: State, { remote }, { slot }) => [
        ...remote,
        ...(state[slot] ?? []),
      ]),
      intents: { schema: StateSchema, select: (state: State) => state },
    },
    commands: {
      save: {
        input: Save,
        key: ({ key, value }) => key ?? value,
        optimistic:
          ({ value, slots }) =>
          (state) => {
            const next = { ...state }
            for (const slot of slots) next[slot] = [...(next[slot] ?? []), value]
            return next
          },
        // eslint-disable-next-line overeng/named-args -- Implements the core positional task callback contract.
        task: async (ctx, { value, slots, hold }) => {
          for (const slot of slots) server.set(slot, [...(server.get(slot) ?? []), value])
          children.set(
            value,
            slots.map((slot) => ctx.refetch(remote, { slot })),
          )
          if (hold === true) {
            const finish = Promise.withResolvers<void>()
            finishes.set(value, finish)
            await finish.promise
          }
        },
      },
    },
  })
  const terminal = async (target: unknown) => {
    const { id } = parseSync(TaskRef, target)
    const finished = Promise.withResolvers<void>()
    const check = async () => {
      const history = (await app.control.call('app.tasks')) as { value: Task[] }
      if (history.value.some((task) => task.id === id && task.status !== 'pending') === true)
        finished.resolve()
    }
    const stop = app.subscribe(() => {
      void check().catch(finished.reject)
    })
    try {
      await check()
      await finished.promise
    } finally {
      stop()
    }
  }
  const latest = (slot: string) => calls.findLast((call) => call.slot === slot)!
  const prime = async (slot: string) => {
    app.queries.view.get({ slot })
    latest(slot).gate.resolve()
    await app.idle()
  }
  const cleanup = async () => {
    for (const finish of finishes.values()) finish.resolve()
    for (const call of calls) call.gate.resolve()
    await app.idle()
    app.dispose()
  }
  return { app, children, finishes, latest, prime, terminal, cleanup }
}

test('same-tick unrelated settlement never publishes a fresh source under its append overlay', async () => {
  const f = fixture()
  const frames: AsyncValue<readonly string[]>[] = []
  let stop = () => {}
  try {
    await f.prime('related')
    const saved = await f.app.commands.save({ value: 'x', slots: ['related'], hold: false })
    await f.terminal(saved.result)
    f.app.queries.view.get({ slot: 'unrelated' })
    stop = f.app.subscribe(() => frames.push(f.app.queries.view.peek({ slot: 'related' }).value))
    f.latest('related').gate.resolve()
    f.latest('unrelated').gate.resolve()
    await f.app.idle()
    expect(frames.length).toBeGreaterThan(0)
    for (const frame of frames) expect(frame).toMatchObject({ value: ['x'] })
    expect(f.app.queries.view.peek({ slot: 'related' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: ['x'],
    })
  } finally {
    stop()
    await f.cleanup()
  }
})

test('shared-source owners release as a cohort without losing a ready successor intent', async () => {
  const f = fixture()
  const frames: Array<{
    left: AsyncValue<readonly string[]>
    right: AsyncValue<readonly string[]>
  }> = []
  let stop = () => {}
  try {
    await f.prime('left')
    await f.prime('right')
    const pair = await f.app.commands.save({ value: 'p', slots: ['left', 'right'], hold: false })
    await f.terminal(pair.result)
    const superseded = f.latest('right')
    const next = await f.app.commands.save({ value: 'q', slots: ['right'], hold: false })
    await f.terminal(next.result)
    stop = f.app.subscribe(() =>
      frames.push({
        left: f.app.queries.view.peek({ slot: 'left' }).value,
        right: f.app.queries.view.peek({ slot: 'right' }).value,
      }),
    )
    superseded.gate.resolve()
    f.latest('right').gate.resolve()
    await f.terminal(f.children.get('q')![0]!)
    expect(f.app.queries.intents.get().value).toEqual({ left: ['p'], right: ['p', 'q'] })
    expect(f.app.queries.view.peek({ slot: 'right' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: ['p', 'q'],
    })
    f.latest('left').gate.resolve()
    await f.app.idle()
    expect(f.app.queries.intents.get().value).toEqual({})
    for (const frame of frames) {
      expect(frame.left).toMatchObject({ value: ['p'] })
      expect(frame.right).toMatchObject({ value: ['p', 'q'] })
      expect(frame.left._tag).toBe(frame.right._tag)
    }
  } finally {
    stop()
    await f.cleanup()
  }
})

test('later staged owners cannot extend or overwrite a completed source epoch', async () => {
  const f = fixture()
  const frames: AsyncValue<readonly string[]>[] = []
  let stop = () => {}
  try {
    await f.prime('shared')
    const first = await f.app.commands.save({ value: 'a', slots: ['shared'], hold: true })
    f.latest('shared').gate.resolve()
    await f.terminal(f.children.get('a')![0]!)
    expect(f.app.commands.save.task('a').value?.status).toBe('pending')
    const second = await f.app.commands.save({ value: 'b', slots: ['shared'], hold: true })
    f.latest('shared').gate.resolve()
    await f.terminal(f.children.get('b')![0]!)
    stop = f.app.subscribe(() => frames.push(f.app.queries.view.peek({ slot: 'shared' }).value))
    f.finishes.get('a')!.resolve()
    await f.terminal(first.result)
    // Older truth progresses despite a later owner still running. Its newer truth stays withheld.
    expect(f.app.commands.save.task('b').value?.status).toBe('pending')
    expect(f.app.queries.intents.get().value).toEqual({ shared: ['b'] })
    expect(f.app.queries.remote.peek({ slot: 'shared' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: ['a'],
    })
    expect(f.app.queries.view.peek({ slot: 'shared' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: ['a', 'b'],
    })
    f.finishes.get('b')!.resolve()
    await f.terminal(second.result)
    await f.app.idle()
    for (const frame of frames) expect(frame).toMatchObject({ value: ['a', 'b'] })
    expect(f.app.queries.view.peek({ slot: 'shared' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: ['a', 'b'],
    })
  } finally {
    stop()
    await f.cleanup()
  }
})

test('a same-key successor cannot acknowledge a cohort-blocked childless predecessor', async () => {
  const f = fixture()
  const frames: AsyncValue<readonly string[]>[] = []
  let stop = () => {}
  try {
    await f.prime('shared')
    await f.prime('other')
    const coOwner = await f.app.commands.save({ value: 'q', slots: ['shared'], hold: true })
    const superseded = f.latest('shared')
    const predecessor = await f.app.commands.save({
      key: 'k',
      value: 'p',
      slots: ['shared'],
      hold: false,
    })
    await f.terminal(predecessor.result)
    superseded.gate.resolve()
    f.latest('shared').gate.resolve()
    await f.terminal(f.children.get('p')![0]!)
    expect(f.app.queries.intents.get().value).toEqual({ shared: ['q', 'p'] })
    stop = f.app.subscribe(() => frames.push(f.app.queries.view.peek({ slot: 'shared' }).value))
    const successor = await f.app.commands.save({
      key: 'k',
      value: 'n',
      slots: ['other'],
      hold: false,
    })
    await f.terminal(successor.result)
    f.latest('other').gate.resolve()
    await f.terminal(f.children.get('n')![0]!)
    expect(f.app.queries.intents.get().value).toEqual({ shared: ['q', 'p'], other: ['n'] })
    expect(f.app.queries.view.peek({ slot: 'shared' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: ['q', 'p'],
    })
    f.finishes.get('q')!.resolve()
    await f.terminal(coOwner.result)
    await f.app.idle()
    for (const frame of frames) expect(frame).toMatchObject({ value: ['q', 'p'] })
    expect(f.app.queries.view.peek({ slot: 'shared' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: ['q', 'p'],
    })
    expect(f.app.queries.view.peek({ slot: 'other' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: ['n'],
    })
    expect(f.app.queries.intents.get().value).toEqual({})
  } finally {
    stop()
    await f.cleanup()
  }
})
