// @vitest-environment happy-dom
import { Effect, Schema } from 'effect'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import { expect, test, vi } from 'vitest'

import { AtomApp, useQuery, useSnapshot } from '../src/effect-atom/index.ts'

const Empty = Schema.Struct({})

test.each(['query', 'snapshot'] as const)(
  'mounted %s activates an async source and reaches Success without another trigger',
  async (hook) => {
    vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
    const loaded = Promise.withResolvers<number>()
    let loads = 0
    const detail = AtomApp.asyncQuery(
      Empty,
      Schema.Finite,
      () =>
        Effect.promise(() => {
          loads++
          return loaded.promise
        }),
      { description: 'Read detail.' },
    )
    const app = AtomApp.make('mounted-async', {}, () => ({ queries: { detail }, commands: {} }))
    const container = document.createElement('div')
    document.body.append(container)
    const root = createRoot(container)
    const QueryView = () => {
      const { value } = useQuery(app.queries.detail, {})
      return React.createElement('span', null, value._tag === 'Success' ? value.value : value._tag)
    }
    const SnapshotView = () => {
      const frame = useSnapshot(app, [{ name: 'detail', input: {} }])
      return React.createElement('span', null, JSON.stringify(frame.queries[0]?.value))
    }
    try {
      await React.act(async () => {
        root.render(React.createElement(hook === 'query' ? QueryView : SnapshotView))
      })
      expect(loads).toBe(1)
      expect(container.textContent).toContain('Loading')
      await React.act(async () => {
        loaded.resolve(9)
        await loaded.promise
      })
      expect(container.textContent).toContain(hook === 'query' ? '9' : '"_tag":"Success"')
      expect(loads).toBe(1)
    } finally {
      await React.act(async () => {
        root.unmount()
      })
      container.remove()
      await app.dispose()
      vi.unstubAllGlobals()
    }
  },
)
