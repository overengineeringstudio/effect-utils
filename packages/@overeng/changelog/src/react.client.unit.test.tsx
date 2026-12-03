// @vitest-environment happy-dom
import * as React from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import type { Entry } from './contract.ts'
import {
  ChangelogView,
  useChangelogBaseline,
  useChangelogUnseen,
  type ChangelogLoad,
} from './react.tsx'
import { makeSeenStore, type ChangelogSeenStore } from './seen.ts'

declare global {
  /** Tells React this environment drives renders through `act`. */
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true

const entries: ReadonlyArray<Entry<string, object>> = [
  {
    id: '2026-10-11-context',
    date: '2026-10-11',
    title: 'Context usage',
    summary: 'Visible in the sidebar.',
  },
  { id: '2026-10-10-tree', date: '2026-10-10', title: 'Tree alignment', summary: 'Rows line up.' },
]
const ids = entries.map((entry) => entry.id)
const ready: ChangelogLoad<Entry<string, object>> = { _tag: 'Ready', entries }
const noop = () => undefined

/** Host chrome as a product would build it: an unread dot plus the open list. */
const Host = ({ store }: { readonly store: ChangelogSeenStore }) => {
  const baseline = useChangelogBaseline(store)
  const unseen = useChangelogUnseen({ store: store, entryIds: ids })
  return (
    <>
      <span data-testid="dot">{unseen === true ? 'unseen' : 'seen'}</span>
      <ChangelogView state={ready} baseline={baseline} onRetry={noop} />
    </>
  )
}

/** Retry is the host's: it switches the manifest load back to `Loading`. */
const RetryHost = () => {
  const [state, setState] = React.useState<ChangelogLoad<Entry<string, object>>>({ _tag: 'Failed' })
  return <ChangelogView state={state} onRetry={() => setState({ _tag: 'Loading' })} />
}

let container: HTMLDivElement
let root: Root

beforeEach(() => {
  localStorage.clear()
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
})

afterEach(() => {
  React.act(() => root.unmount())
  container.remove()
  localStorage.clear()
})

const render = (element: React.ReactElement) => React.act(() => root.render(element))
const dot = () => container.querySelector('[data-testid="dot"]')?.textContent
/** Group kinds and their entry titles, in document order. */
const groups = () =>
  [...container.querySelectorAll('[data-changelog-group]')].map((group) => ({
    kind: group.getAttribute('data-changelog-group'),
    titles: [...group.querySelectorAll('[data-changelog-part="title"]')].map(
      (title) => title.textContent,
    ),
  }))
const storeFor = () => makeSeenStore({ product: 'app', channel: 'stable', storage: localStorage })

describe('seen hooks on the client', () => {
  it('keeps the open list grouped by its baseline while the unread dot clears', () => {
    const store = storeFor()
    store.acknowledge(['2026-10-10-tree'])
    render(<Host store={store} />)
    const before = [
      { kind: 'fresh', titles: ['Context usage'] },
      { kind: 'recent', titles: ['Tree alignment'] },
    ]
    expect(groups()).toEqual(before)
    expect(dot()).toBe('unseen')

    React.act(() => {
      store.acknowledge(ids)
    })
    expect(dot()).toBe('seen')
    expect(groups()).toEqual(before)

    React.act(() => root.unmount())
    root = createRoot(container)
    render(<Host store={store} />)
    expect(groups()).toEqual([{ kind: 'recent', titles: ['Context usage', 'Tree alignment'] }])
    expect(dot()).toBe('seen')
  })

  it('shows a first visit as one group and clears the dot without regrouping', () => {
    const store = storeFor()
    render(<Host store={store} />)
    expect(groups()).toEqual([{ kind: 'firstVisit', titles: ['Context usage', 'Tree alignment'] }])
    expect(dot()).toBe('unseen')
    React.act(() => {
      store.acknowledge(ids)
    })
    expect(dot()).toBe('seen')
    expect(groups()).toEqual([{ kind: 'firstVisit', titles: ['Context usage', 'Tree alignment'] }])
  })

  it('accepts a legacy reader returning freshly decoded equivalent cursors', () => {
    const store = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage: localStorage,
      legacy: () => ({ visited: true, entryIds: ['2026-10-10-tree'] }),
    })
    render(<Host store={store} />)
    expect(dot()).toBe('unseen')
    expect(groups()).toEqual([
      { kind: 'fresh', titles: ['Context usage'] },
      { kind: 'recent', titles: ['Tree alignment'] },
    ])
    React.act(() => {
      store.acknowledge(ids)
    })
    expect(dot()).toBe('seen')
  })

  it('clears the dot when another tab acknowledges the same cursor', () => {
    const store = storeFor()
    render(<Host store={store} />)
    expect(dot()).toBe('unseen')
    React.act(() => {
      storeFor().acknowledge(ids)
      dispatchEvent(new StorageEvent('storage', { key: store.key, storageArea: localStorage }))
    })
    expect(dot()).toBe('seen')
    expect(groups()).toEqual([{ kind: 'firstVisit', titles: ['Context usage', 'Tree alignment'] }])
  })
})

describe('ChangelogView on the client', () => {
  it('keeps focus inside the view when retry unmounts its own control', () => {
    render(<RetryHost />)
    const retry = container.querySelector('[data-changelog-part="retry"]')
    if (retry === null) throw new Error('retry control is not rendered')
    // A detail-0 click is what assistive technology and `element.click()` produce.
    React.act(() => {
      retry.dispatchEvent(
        new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, detail: 0 }),
      )
    })
    expect(container.querySelector('[data-changelog-part="retry"]')).toBeNull()
    expect(container.querySelector('[role="status"]')).not.toBeNull()
    expect(document.activeElement).toBe(container.querySelector('[data-changelog-part="root"]'))
  })
})
