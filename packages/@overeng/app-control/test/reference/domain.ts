import { Effect, Schema } from 'effect'

import details from '../fixtures/details.json' with { type: 'json' }
import remote from '../fixtures/remote.json' with { type: 'json' }
import seed from '../fixtures/seed.json' with { type: 'json' }
import syncSeed from '../fixtures/sync-seed.json' with { type: 'json' }
import { initialProbe, type ProbeState } from './probe.ts'

/** Folder scopes exposed by the reference Inbox. */
export const Folder = Schema.Literals(['all', 'work', 'personal'])
/** List filters supported by the reference Inbox. */
export const Filter = Schema.Literals(['all', 'unread', 'archived'])
/** Seeded Inbox row shape shared by list and selection queries. */
export const Item = Schema.Struct({
  id: Schema.String,
  title: Schema.String,
  folder: Schema.Literals(['work', 'personal']),
  unread: Schema.Boolean,
  archived: Schema.Boolean,
  createdAt: Schema.String,
})
/** Navigation, presentation, toast, and synchronization state. */
export const View = Schema.Struct({
  folder: Folder,
  filter: Filter,
  selectedId: Schema.NullOr(Schema.String),
  toast: Schema.NullOr(Schema.String),
  settingsOpen: Schema.Boolean,
  theme: Schema.Literals(['light', 'dark']),
  density: Schema.Literals(['comfortable', 'compact']),
  syncStatus: Schema.Literals(['idle', 'syncing', 'error']),
  syncError: Schema.NullOr(Schema.String),
  syncBatch: Schema.Finite,
})
/** Badge and filter counts, including the benchmark's intentional count defects. */
export const Counts = Schema.Struct({
  total: Schema.Finite,
  unreadByFolder: Schema.Struct({ work: Schema.Finite, personal: Schema.Finite }),
  filters: Schema.Struct({ all: Schema.Finite, unread: Schema.Finite, archived: Schema.Finite }),
})
/** Server-owned detail returned by the asynchronous detail query. */
export const Detail = Schema.Struct({
  id: Schema.String,
  body: Schema.String,
  starred: Schema.Boolean,
})
/** Optimistic starred flags indexed by item identifier. */
export const Stars = Schema.Record(Schema.String, Schema.Boolean)
/** Input schema for commands and queries targeting a single item. */
export const Id = Schema.Struct({ id: Schema.String })
/** Input schema for operations that accept no fields. */
export const Empty = Schema.Struct({})
/** Archive input retaining the originating UI surface for badge-skew parity. */
export const Archive = Schema.Struct({
  id: Schema.String,
  from: Schema.Literals(['list', 'detail']),
})
/** Requested remote starred state for an item. */
export const Star = Schema.Struct({ id: Schema.String, starred: Schema.Boolean })
/** Settings-panel visibility command input. */
export const Settings = Schema.Struct({ open: Schema.Boolean })
/** Typed failures emitted by the deterministic detail and star server. */
export const RemoteError = Schema.Struct({
  _tag: Schema.Literals(['ItemNotFound', 'RemoteRejected']),
  message: Schema.String,
  id: Schema.String,
})
/** Complete reference state, including intentional benchmark bug bookkeeping. */
export interface State {
  items: (typeof Item.Type)[]
  view: typeof View.Type
  undo: string[]
  badgeSkew: { work: number; personal: number }
  frozenUnread: number | null
  stars: Record<string, boolean>
  /** Test-only conformance probe state; no benchmark query reads it. */
  probe: typeof ProbeState.Type
}
/** Create independent seeded state for a conformance run. */
export const initial = (): State => ({
  items: Schema.decodeUnknownSync(Schema.Array(Item))(seed).slice(),
  view: {
    folder: 'all',
    filter: 'all',
    selectedId: null,
    toast: null,
    settingsOpen: false,
    theme: 'light',
    density: 'comfortable',
    syncStatus: 'idle',
    syncError: null,
    syncBatch: 0,
  },
  undo: [],
  badgeSkew: { work: 0, personal: 0 },
  frozenUnread: null,
  stars: Object.fromEntries(seed.map((item) => [item.id, false])),
  probe: initialProbe(),
})
const folderItems = (s: State) =>
  s.items.filter((i) => s.view.folder === 'all' || i.folder === s.view.folder)
const unreadCount = (s: State) => folderItems(s).filter((i) => i.unread && !i.archived).length
/** Select rows using the current folder and archive/unread filter. */
export const visibleItems = (s: State) =>
  folderItems(s).filter((i) =>
    s.view.filter === 'archived'
      ? i.archived
      : !i.archived && (s.view.filter !== 'unread' || i.unread),
  )
/** Resolve the selected row, or null when no matching selection exists. */
export const selected = (s: State) => s.items.find((i) => i.id === s.view.selectedId) ?? null
/** Compute badges while preserving skewed folder and frozen unread counts. */
export const countsOf = (s: State) => {
  const rows = folderItems(s)
  return {
    total: s.items.length,
    unreadByFolder: {
      work:
        s.items.filter((i) => i.folder === 'work' && i.unread && !i.archived).length +
        s.badgeSkew.work,
      personal:
        s.items.filter((i) => i.folder === 'personal' && i.unread && !i.archived).length +
        s.badgeSkew.personal,
    },
    filters: {
      all: rows.filter((i) => !i.archived).length,
      unread: s.frozenUnread ?? unreadCount(s),
      archived: rows.filter((i) => i.archived).length,
    },
  }
}
const changeItem = (
  s: State,
  id: string,
  f: (item: typeof Item.Type) => typeof Item.Type,
): State => {
  if (s.items.some((i) => i.id === id) === false) throw new Error(`Unknown item: ${id}`)
  const next = {
    ...s,
    items: s.items.map((i) => (i.id === id ? f(i) : i)),
    badgeSkew: { work: 0, personal: 0 },
  }
  return { ...next, frozenUnread: s.frozenUnread === null ? null : unreadCount(next) }
}
/** Build a view-only state update without resetting frozen unread counts. */
export const patchView =
  (patch: Partial<typeof View.Type>) =>
  (s: State): State => ({ ...s, view: { ...s.view, ...patch } })
/** Select an item and mark it read. */
export const openItem =
  ({ id }: typeof Id.Type) =>
  (s: State): State => ({
    ...changeItem(s, id, (i) => ({ ...i, unread: false })),
    view: { ...s.view, selectedId: id },
  })
/** Mark an item unread through the shared item-update bookkeeping. */
export const markUnread =
  ({ id }: typeof Id.Type) =>
  (s: State) =>
    changeItem(s, id, (i) => ({ ...i, unread: true }))
/** Archive an item, preserving the intentional detail-origin badge skew. */
export const archive =
  ({ id, from }: typeof Archive.Type) =>
  (s: State): State => {
    const item = s.items.find((i) => i.id === id)
    if (item === undefined) throw new Error(`Unknown item: ${id}`)
    const next = changeItem(s, id, (i) => ({ ...i, archived: true }))
    return {
      ...next,
      undo: [...s.undo, id],
      view: { ...s.view, toast: `Archived ${item.title}` },
      badgeSkew: {
        ...next.badgeSkew,
        [item.folder]: from === 'detail' && item.unread === true && item.archived === false ? 1 : 0,
      },
    }
  }
/** Restore an archived item without consuming the undo queue. */
export const unarchive =
  ({ id }: typeof Id.Type) =>
  (s: State) =>
    changeItem(s, id, (i) => ({ ...i, archived: false }))
/** Undo the oldest queued archive, intentionally not the most recent one. */
export const undo = (s: State): State => {
  const first = s.undo[0]
  const next =
    first !== undefined && first !== ''
      ? changeItem(s, first, (i) => ({ ...i, archived: false }))
      : s
  return { ...next, undo: s.undo.slice(1), view: { ...s.view, toast: null } }
}
/** Dismiss the archive toast and discard its undo history. */
export const dismissToast = (s: State): State => ({
  ...s,
  undo: [],
  view: { ...s.view, toast: null },
})
/** Change navigation and release any intentionally frozen unread count. */
export const navigation =
  (patch: Partial<typeof View.Type>) =>
  (s: State): State => ({ ...patchView(patch)(s), frozenUnread: null })
/** Deliver a seeded sync batch while retaining the unread-filter freeze defect. */
export const deliver = (s: State): State => {
  const batch = s.view.syncBatch + 1
  return {
    ...s,
    frozenUnread: s.view.filter === 'unread' ? (s.frozenUnread ?? unreadCount(s)) : null,
    items: [
      ...s.items,
      ...Schema.decodeUnknownSync(Schema.Array(Item))(syncSeed).map((i) => ({
        id: batch === 1 ? i.id : `${i.id}-batch-${batch}`,
        title: i.title,
        folder: i.folder,
        unread: i.unread,
        archived: i.archived,
        createdAt: i.createdAt,
      })),
    ],
    view: { ...s.view, syncStatus: 'idle', syncBatch: batch },
  }
}
/** Create an isolated deterministic detail/star server with seeded latency and failures. */
export const fakeServer = () => {
  const records = new Map(details.map((detail) => [detail.id, { ...detail }]))
  return {
    detail: ({ id }: typeof Id.Type) =>
      Effect.gen(function* () {
        yield* Effect.sleep(remote.latencyMs)
        const record = records.get(id)
        if (record === undefined)
          return yield* Effect.fail({ _tag: 'ItemNotFound', message: `No detail for ${id}`, id })
        return { ...record }
      }),
    star: ({ id, starred }: typeof Star.Type) =>
      Effect.gen(function* () {
        yield* Effect.sleep(remote.latencyMs)
        if (id === remote.starFailureId)
          return yield* Effect.fail({
            _tag: remote.starFailure.tag,
            message: remote.starFailure.message,
            id,
          })
        const record = records.get(id)
        if (record === undefined)
          return yield* Effect.fail({ _tag: 'ItemNotFound', message: `No detail for ${id}`, id })
        records.set(id, { ...record, starred })
      }),
  }
}
