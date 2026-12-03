import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'
import { expect, test } from 'vitest'

import { AtomApp } from '../src/effect-atom/index.ts'
import { validateDocument } from '../src/protocol.ts'
import { createInbox } from './reference/inbox.ts'

test('P9 identical keyed commands return the same TaskRef without repeating optimistic apply', async () => {
  const app = createInbox()
  try {
    const first = await app.commands.starRemote({ id: 'work-03', starred: true })
    const second = await app.commands.starRemote({ id: 'work-03', starred: true })
    expect(second.result).toEqual(first.result)
    expect(app.queries.stars.get().value['work-03']).toBe(true)
    const pending = await app.control.call('app.tasks')
    expect(pending).toMatchObject({
      value: [expect.objectContaining({ name: 'starRemote', key: 'work-03', status: 'pending' })],
    })
    await app.idle()
    expect(app.queries.stars.get().value['work-03']).toBe(false)
    const settled = await app.control.call('app.tasks')
    expect(settled).toMatchObject({
      value: [
        expect.objectContaining({
          status: 'failed',
          error: {
            tag: 'RemoteRejected',
            message: 'Star rejected for work-03',
            data: { _tag: 'RemoteRejected', message: 'Star rejected for work-03', id: 'work-03' },
          },
        }),
      ],
    })
    const next = await app.commands.starRemote({ id: 'work-03', starred: true })
    expect(next.result).not.toEqual(first.result)
    await app.idle()
  } finally {
    await app.close()
  }
})

test('P9 snapshot, command and idle frames atomically retain distinct parameter inputs', async () => {
  const app = createInbox()
  const queries = [
    'stars',
    { name: 'itemDetail', input: { id: 'work-01' } },
    { name: 'itemDetail', input: { id: 'work-02' } },
    { name: 'detailView', input: { id: 'work-01' } },
  ]
  try {
    const initial = await app.control.call('app.snapshot', { queries })
    expect(initial).toMatchObject({
      revision: expect.any(Number),
      queries: [
        { name: 'stars', input: {}, value: expect.any(Object) },
        { name: 'itemDetail', input: { id: 'work-01' }, value: { _tag: 'Loading', stale: false } },
        { name: 'itemDetail', input: { id: 'work-02' }, value: { _tag: 'Loading', stale: false } },
        { name: 'detailView', input: { id: 'work-01' }, value: { _tag: 'Loading', stale: false } },
      ],
    })
    const loaded = await app.control.call('app.idle', { returnQueries: queries })
    expect(loaded).toMatchObject({
      queries: [
        { name: 'stars', input: {}, value: expect.any(Object) },
        {
          name: 'itemDetail',
          input: { id: 'work-01' },
          value: { _tag: 'Success', value: { id: 'work-01', starred: false } },
        },
        {
          name: 'itemDetail',
          input: { id: 'work-02' },
          value: { _tag: 'Success', value: { id: 'work-02', starred: false } },
        },
        {
          name: 'detailView',
          input: { id: 'work-01' },
          value: { _tag: 'Success', value: { id: 'work-01', starred: false } },
        },
      ],
    })
    const receipt = (await app.control.call('app.invoke', {
      name: 'starRemote',
      input: { id: 'work-01', starred: true },
      returnQueries: queries,
    })) as { revision: number; queries: unknown[] }
    expect(receipt.queries).toMatchObject([
      { name: 'stars', input: {}, value: { 'work-01': true } },
      { name: 'itemDetail', input: { id: 'work-01' }, value: { value: { starred: false } } },
      { name: 'itemDetail', input: { id: 'work-02' }, value: { value: { starred: false } } },
      { name: 'detailView', input: { id: 'work-01' }, value: { value: { starred: true } } },
    ])
    // Pending remote work cannot publish a torn optimistic projection frame.
    expect(await app.control.call('app.snapshot', { queries })).toEqual({
      revision: receipt.revision,
      queries: receipt.queries,
    })
    await app.idle()
  } finally {
    await app.close()
  }
})

test('P9 refetch retains stale values and validated error.data in Loading and projections', async () => {
  const input = Schema.Struct({ id: Schema.String })
  const value = Schema.Struct({ id: Schema.String, version: Schema.Finite })
  const errors = Schema.TaggedStruct('Unavailable', {
    message: Schema.String,
    id: Schema.String,
  })
  const domainError = { _tag: 'Unavailable', message: 'Try again', id: 'one' }
  const wireError = { tag: 'Unavailable', message: 'Try again', data: domainError }
  const gate = Promise.withResolvers<void>()
  let attempt = 0
  const app = AtomApp.make('p9', { offset: 0 }, ({ state }) => {
    const detail = AtomApp.asyncQuery(
      input,
      value,
      ({ id }) =>
        Effect.gen(function* () {
          const current = ++attempt
          if (current === 2) return yield* Effect.fail(domainError)
          if (current === 3) yield* Effect.promise(() => gate.promise)
          return { id, version: current }
        }),
      { refetch: 'refresh', errors },
    )
    const projected = AtomApp.projectedQuery({ detail }, (s: { offset: number }, { detail }) => ({
      ...detail,
      version: detail.version + s.offset,
    }))
    return {
      queries: {
        detail,
        projected,
        offset: Atom.make((get) => get(state).offset).pipe(AtomApp.query(Schema.Finite)),
      },
      commands: {},
    }
  })
  try {
    expect(app.queries.detail.get({ id: 'one' }).value).toEqual({ _tag: 'Loading', stale: false })
    await app.idle()
    await app.control.call('app.invoke', { name: 'refresh', input: { id: 'one' } })
    await app.idle()
    const failed = {
      _tag: 'Failure',
      stale: true,
      value: { id: 'one', version: 1 },
      error: wireError,
    }
    expect(app.queries.detail.get({ id: 'one' }).value).toEqual(failed)
    expect(app.queries.projected.get({ id: 'one' }).value).toEqual(failed)
    const op = app.control.describe().ops.find((op) => op.name === 'detail')!
    const envelope = app.queries.detail.get({ id: 'one' })
    expect(() => validateDocument(op.output, envelope)).not.toThrow()
    expect(() =>
      validateDocument(op.output, {
        ...envelope,
        value: { ...failed, error: { ...wireError, data: { ...domainError, id: 123 } } },
      }),
    ).toThrow()
    await app.control.call('app.invoke', { name: 'refresh', input: { id: 'one' } })
    const loading = {
      _tag: 'Loading',
      stale: true,
      value: { id: 'one', version: 1 },
      error: wireError,
    }
    expect(app.queries.detail.get({ id: 'one' }).value).toEqual(loading)
    expect(app.queries.projected.get({ id: 'one' }).value).toEqual(loading)
    expect(() => validateDocument(op.output, app.queries.detail.get({ id: 'one' }))).not.toThrow()
    gate.resolve()
    await app.idle()
    const success = { _tag: 'Success', stale: false, value: { id: 'one', version: 3 } }
    expect(app.queries.detail.get({ id: 'one' }).value).toEqual(success)
    expect(app.queries.projected.get({ id: 'one' }).value).toEqual(success)
  } finally {
    gate.resolve()
    await app.close()
  }
})

test('passive render snapshots never start loaders or publish to existing subscribers', async () => {
  const loads: string[] = []
  const detail = AtomApp.asyncQuery(Schema.Struct({ id: Schema.String }), Schema.String, ({ id }) =>
    Effect.sync(() => {
      loads.push(id)
      return id
    }),
  )
  const preview = AtomApp.projectedQuery({ detail }, (_state: number, values) => values.detail, {
    value: Schema.String,
  })
  const app = AtomApp.make('render-lifecycle', 0, ({ state }) => ({
    queries: {
      value: Atom.make((get) => get(state)).pipe(AtomApp.query(Schema.Finite)),
      detail,
      preview,
    },
    commands: {},
  }))
  let rendering = false
  const publications: boolean[] = []
  const stopList = app.queries.value.subscribe(() => publications.push(rendering))
  const stops: (() => void)[] = [stopList]
  try {
    const revision = app.queries.value.peek().revision
    rendering = true
    expect(app.queries.detail.peek({ id: 'one' }).value).toEqual({
      _tag: 'Loading',
      stale: false,
    })
    expect(app.queries.preview.peek({ id: 'one' }).value).toEqual({
      _tag: 'Loading',
      stale: false,
    })
    const frame = app.peekSnapshot([
      { name: 'detail', input: { id: 'one' } },
      { name: 'preview', input: { id: 'two' } },
    ])
    rendering = false
    expect(frame.revision).toBe(revision)
    expect(frame.queries.map((entry) => entry.value)).toEqual([
      { _tag: 'Loading', stale: false },
      { _tag: 'Loading', stale: false },
    ])
    expect(loads).toEqual([])
    expect(publications).toEqual([])
    expect(app.queries.tasks.peek().value).toEqual([])
    // Both hook subscription paths activate only after rendering has finished.
    stops.push(app.queries.preview.subscribe(() => {}, { id: 'one' }))
    stops.push(app.watch(() => {}, [{ name: 'preview', input: { id: 'two' } }]))
    await app.idle()
    expect(loads).toEqual(['one', 'two'])
    expect(publications.length).toBeGreaterThan(0)
    expect(publications.every((duringRender) => duringRender === false)).toBe(true)
    expect(app.queries.preview.peek({ id: 'two' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 'two',
    })
  } finally {
    rendering = false
    for (const stop of stops) stop()
    await app.close()
  }
})
