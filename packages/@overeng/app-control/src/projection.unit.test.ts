import { test, expect } from 'vitest'

import { defineApp } from './app.ts'
import { asyncQuery, projectedQuery } from './async.ts'
import { documentSchema, Empty, TaskRef } from './schema.ts'

test('projected queries share private source caches, combine committed state and propagate async states', async () => {
  const initialFirst = Promise.withResolvers<number>(),
    retriedFirst = Promise.withResolvers<number>(),
    initialSecond = Promise.withResolvers<number>()
  const input = documentSchema<{ id: string }>({
    type: 'object',
    properties: { id: { type: 'string' } },
    required: ['id'],
  })
  const number = documentSchema<number>({ type: 'number' })
  let firstCalls = 0,
    secondCalls = 0,
    state = { offset: 10 }
  const first = asyncQuery(input, number, () =>
    ++firstCalls === 1 ? initialFirst.promise : retriedFirst.promise,
  )
  const second = asyncQuery(input, number, () => {
    secondCalls++
    return initialSecond.promise
  })
  const rendered = projectedQuery(
    { first, second },
    (state: { offset: number }, values) => state.offset + values.first + values.second,
    { value: number, description: 'Rendered sum with a local overlay.' },
  )
  const listeners = new Set<() => void>()
  let duringCommand: unknown
  const app = defineApp({
    identity: { app: 'projection' },
    state: {
      get: () => state,
      subscribeCommits: (listener) => {
        listeners.add(listener)
        return () => {
          listeners.delete(listener)
        }
      },
    },
    queries: { rendered },
    commands: {
      refetch: {
        input: Empty,
        output: TaskRef,
        description: 'Refetch private first source.',
        run: (ctx) => ctx.refetch(first, { id: 'a' }),
      },
      setOffset: {
        input: documentSchema<{ offset: number }>({
          type: 'object',
          properties: { offset: { type: 'number' } },
          required: ['offset'],
        }),
        description: 'Change local overlay.',
        run: (_ctx, input) => {
          state = { offset: input.offset }
          for (const listener of listeners) listener()
          duringCommand = app.queries.rendered.get({ id: 'a' }).value
        },
      },
    },
  })
  try {
    expect(app.control.describe().ops.map((op) => op.name)).toEqual([
      'refetch',
      'rendered',
      'setOffset',
      'tasks',
    ])
    expect(app.queries.rendered.get({ id: 'a' }).value).toEqual({ _tag: 'Loading', stale: false })
    app.queries.rendered.get({ id: 'a' })
    expect([firstCalls, secondCalls]).toEqual([1, 1])
    initialFirst.resolve(1)
    initialSecond.resolve(2)
    await app.idle()
    expect(app.queries.rendered.get({ id: 'a' }).value).toEqual({
      _tag: 'Success',
      stale: false,
      value: 13,
    })
    await app.commands.refetch({})
    expect(app.queries.rendered.get({ id: 'a' }).value).toEqual({
      _tag: 'Loading',
      stale: true,
      value: 13,
    })
    const changed = await app.commands.setOffset({ offset: 20 })
    expect(duringCommand).toEqual({ _tag: 'Loading', stale: true, value: 13 })
    const local = app.queries.rendered.get({ id: 'a' })
    expect(local).toEqual({
      revision: changed.revision,
      value: { _tag: 'Loading', stale: true, value: 23 },
    })
    expect(await app.control.call('app.query', { name: 'rendered', input: { id: 'a' } })).toEqual(
      local,
    )
    retriedFirst.reject({ tag: 'Offline', message: 'No network' })
    await app.idle()
    expect(app.queries.rendered.get({ id: 'a' }).value).toEqual({
      _tag: 'Failure',
      stale: true,
      value: 23,
      error: { tag: 'Offline', message: 'No network' },
    })
    expect([firstCalls, secondCalls]).toEqual([2, 1])
    await expect(
      app.control.call('app.query', { name: 'first', input: { id: 'a' } }),
    ).rejects.toMatchObject({ tag: 'UnknownOp' })
  } finally {
    app.dispose()
  }
})
