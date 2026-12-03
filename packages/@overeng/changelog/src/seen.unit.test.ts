// @vitest-environment happy-dom
import { Schema } from 'effect'
import { describe, expect, it } from 'vitest'

import {
  acknowledgeEntryIds,
  ChangelogSeen,
  groupEntries,
  hasUnseen,
  initialSeen,
  makeSeenStore,
  mergeSeen,
  seenStorageKey,
  unseenEntries,
  type SeenStorage,
} from './seen.ts'

const entries = [
  { id: '2026-10-11-context', title: 'Context details' },
  { id: '2026-10-10-tree', title: 'Tree alignment' },
] as const
const ids = entries.map((entry) => entry.id)

const memoryStorage = (): SeenStorage & { readonly items: Map<string, string> } => {
  const items = new Map<string, string>()
  return {
    items,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => {
      items.set(key, value)
    },
  }
}

describe('seen membership', () => {
  it('first visit is unacknowledged and acknowledging marks every id seen', () => {
    expect(initialSeen.visited).toBe(false)
    expect(unseenEntries({ entries: entries, seen: initialSeen })).toEqual(entries)
    expect(hasUnseen({ entryIds: ids, seen: initialSeen })).toBe(true)
    const opened = acknowledgeEntryIds({ entryIds: ids, seen: initialSeen })
    expect(opened.visited).toBe(true)
    expect(unseenEntries({ entries: entries, seen: opened })).toEqual([])
    expect(hasUnseen({ entryIds: ids, seen: opened })).toBe(false)
  })

  it('uses membership only, never versions or dates', () => {
    const seen = { visited: true, entryIds: [entries[0].id] }
    expect(unseenEntries({ entries: entries, seen: seen })).toEqual([entries[1]])
    expect(
      unseenEntries({
        entries: entries,
        seen: acknowledgeEntryIds({ entryIds: [entries[1].id], seen: seen }),
      }),
    ).toEqual([])
  })

  it('retains acknowledgements through rollbacks and skipped builds', () => {
    const opened = acknowledgeEntryIds({ entryIds: ids, seen: initialSeen })
    const rollback = acknowledgeEntryIds({ entryIds: [entries[1].id], seen: opened })
    expect(rollback.entryIds).toEqual(opened.entryIds)
    expect(acknowledgeEntryIds({ entryIds: [entries[0].id], seen: rollback }).entryIds).toEqual(
      opened.entryIds,
    )
  })

  it('merges concurrent cursors without losing either side', () => {
    const merged = mergeSeen({
      left: { visited: false, entryIds: ['a'] },
      right: { visited: true, entryIds: ['b', 'a'] },
    })
    expect(merged).toEqual({ visited: true, entryIds: ['a', 'b'] })
  })
})

describe('groupEntries', () => {
  it('never claims a diff on the first visit', () => {
    expect(groupEntries({ entries: entries, baseline: initialSeen })).toEqual({
      _tag: 'FirstVisit',
      entries,
    })
  })

  it('splits fresh and recent in manifest order', () => {
    expect(
      groupEntries({ entries: entries, baseline: { visited: true, entryIds: [entries[0].id] } }),
    ).toEqual({
      _tag: 'Returning',
      fresh: [entries[1]],
      recent: [entries[0]],
    })
  })
})

describe('seenStorageKey', () => {
  it('separates products and channels and never contains a build version', () => {
    const keys = ['stable', 'main', 'preview'].map((channel) =>
      seenStorageKey({ product: 'app', channel }),
    )
    expect(new Set(keys).size).toBe(3)
    expect(seenStorageKey({ product: 'other', channel: 'stable' })).not.toBe(keys[0])
  })

  it('cannot collide through separators', () => {
    expect(seenStorageKey({ product: 'a.b', channel: 'c' })).not.toBe(
      seenStorageKey({ product: 'a', channel: 'b.c' }),
    )
  })
})

describe('makeSeenStore', () => {
  it('persists acknowledgements and notifies subscribers', () => {
    const storage = memoryStorage()
    const store = makeSeenStore({ product: 'app', channel: 'stable', storage })
    let notified = 0
    const unsubscribe = store.subscribe(() => {
      notified++
    })
    expect(store.read()).toBe(store.read())
    expect(store.read()).toEqual(initialSeen)
    store.acknowledge(ids)
    expect(notified).toBe(1)
    unsubscribe()
    expect(makeSeenStore({ product: 'app', channel: 'stable', storage }).read()).toEqual({
      visited: true,
      entryIds: ids,
    })
    expect(makeSeenStore({ product: 'app', channel: 'main', storage }).read()).toEqual(initialSeen)
  })

  it('merges with ids another tab stored meanwhile', () => {
    const storage = memoryStorage()
    const first = makeSeenStore({ product: 'app', channel: 'stable', storage })
    const second = makeSeenStore({ product: 'app', channel: 'stable', storage })
    first.read()
    second.acknowledge(['b'])
    expect(first.acknowledge(['a']).entryIds).toEqual(['b', 'a'])
  })

  it('treats corrupt or unreadable storage as a first visit', () => {
    const storage = memoryStorage()
    const store = makeSeenStore({ product: 'app', channel: 'stable', storage })
    storage.items.set(store.key, '{"visited":"yes"}')
    expect(store.read()).toEqual(initialSeen)
    const blocked = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage: {
        getItem: () => {
          throw new Error('SecurityError')
        },
        setItem: () => {
          throw new Error('SecurityError')
        },
      },
    })
    expect(blocked.read()).toEqual(initialSeen)
    expect(blocked.acknowledge(ids).entryIds).toEqual(ids)
    expect(blocked.read().entryIds).toEqual(ids)
  })
})

describe('makeSeenStore legacy reader', () => {
  it('lets the host extract and decode a cursor from its persisted envelope', () => {
    const storage = memoryStorage()
    const legacyKey = 'host.settings'
    const document = JSON.stringify({
      version: 1,
      entries: {
        cursor: {
          version: 1,
          value: { visited: true, entryIds: ['old'] },
          clock: 42,
          writer: 'tab-a',
        },
      },
    })
    storage.items.set(legacyKey, document)
    const decodeDocument = Schema.decodeUnknownSync(
      Schema.fromJsonString(
        Schema.Struct({
          version: Schema.Finite,
          entries: Schema.Struct({
            cursor: Schema.Struct({
              version: Schema.Finite,
              value: Schema.Unknown,
              clock: Schema.Finite,
              writer: Schema.String,
            }),
          }),
        }),
      ),
    )
    const store = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage,
      legacy: () => {
        const raw = storage.getItem(legacyKey)
        if (raw === null) return undefined
        return Schema.decodeUnknownSync(ChangelogSeen)(decodeDocument(raw).entries.cursor.value)
      },
    })
    expect(store.read()).toEqual({ visited: true, entryIds: ['old'] })
    const before = store.read()
    expect(store.read()).toBe(before)
    expect(store.acknowledge(['new'])).toEqual({ visited: true, entryIds: ['old', 'new'] })
    expect(store.read()).toBe(store.read())
    expect(storage.items.get(legacyKey)).toBe(document)
    expect(makeSeenStore({ product: 'app', channel: 'stable', storage }).read()).toEqual({
      visited: true,
      entryIds: ['old', 'new'],
    })
  })

  it('merges current and changing legacy cursors while preserving equivalent snapshots', () => {
    const storage = memoryStorage()
    const key = seenStorageKey({ product: 'app', channel: 'stable' })
    storage.items.set(key, '{"visited":false,"entryIds":["b"]}')
    let legacyIds = ['a', 'b']
    const store = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage,
      legacy: () => ({ visited: true, entryIds: [...legacyIds] }),
    })
    expect(store.read()).toEqual({ visited: true, entryIds: ['b', 'a'] })
    const before = store.read()
    expect(store.read()).toBe(before)
    legacyIds = ['a']
    expect(store.read()).toBe(before)
    legacyIds = ['c']
    expect(store.read()).not.toBe(before)
    expect(store.read().entryIds).toEqual(['b', 'c'])
  })

  it('ignores absent or failing legacy readers without losing current acknowledgements', () => {
    const storage = memoryStorage()
    let unavailable = false
    const store = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage,
      legacy: () => {
        if (unavailable === true) throw new Error('Unreadable legacy document')
        return undefined
      },
    })
    expect(store.read()).toEqual(initialSeen)
    unavailable = true
    expect(store.read()).toBe(initialSeen)
    expect(store.acknowledge(['new'])).toEqual({ visited: true, entryIds: ['new'] })
    expect(store.read()).toEqual({ visited: true, entryIds: ['new'] })
  })
})

describe('makeSeenStore storage events', () => {
  it('re-reads on storage events for its canonical key in its storage area only', () => {
    localStorage.clear()
    const store = makeSeenStore({
      product: 'app',
      channel: 'stable',
      storage: localStorage,
    })
    let notified = 0
    const unsubscribe = store.subscribe(() => {
      notified++
    })
    const before = store.read()
    const otherTab = (key: string | null, storageArea: Storage = localStorage) =>
      dispatchEvent(new StorageEvent('storage', { key, storageArea }))

    localStorage.setItem(store.key, '{"visited":true,"entryIds":["a"]}')
    otherTab(store.key)
    expect(notified).toBe(1)
    expect(store.read()).not.toBe(before)
    expect(store.read()).toEqual({ visited: true, entryIds: ['a'] })

    otherTab(null)
    expect(notified).toBe(2)

    otherTab('unrelated')
    otherTab(store.key, sessionStorage)
    expect(notified).toBe(2)

    unsubscribe()
    otherTab(store.key)
    expect(notified).toBe(2)
    localStorage.clear()
  })
})
