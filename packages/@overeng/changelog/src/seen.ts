import { Option, Schema } from 'effect'

/**
 * Framework-free "seen" model: which changelog entries a reader has acknowledged on this device.
 *
 * Membership is the only signal. Whether an entry is new is decided by its id being absent from
 * the acknowledged set, never by comparing build versions or dates, so rollbacks, skipped builds
 * and non-linear channel histories neither resurrect nor hide entries. Each product and release
 * channel (e.g. `stable`, `main`, `preview`) keeps its own cursor; a build version is never part
 * of the key, otherwise every deploy would reset it.
 */

/** Acknowledged entry ids plus whether the reader has opened the changelog at all. */
export const ChangelogSeen = Schema.Struct({
  visited: Schema.Boolean,
  entryIds: Schema.Array(Schema.String),
}).annotate({ identifier: 'Changelog.Seen' })
export type ChangelogSeen = typeof ChangelogSeen.Type

/** A device that has never opened the changelog. */
export const initialSeen: ChangelogSeen = { visited: false, entryIds: [] }

/** Identifies one seen cursor: a product and one of its stable release channels. */
export interface ChangelogSeenScope {
  /** Product name, as written into its manifests. */
  readonly product: string
  /** Stable release channel; never a build or machine version. */
  readonly channel: string
}

/**
 * Storage key of one cursor. URI-encoded parts are separated by a slash (which is itself encoded).
 */
export const seenStorageKey = ({ product, channel }: ChangelogSeenScope): string =>
  `changelog.seen/${encodeURIComponent(product)}/${encodeURIComponent(channel)}`

/** Entries whose ids have not been acknowledged, in their original order. */
export const unseenEntries = <E extends { readonly id: string }>({
  entries,
  seen,
}: {
  readonly entries: ReadonlyArray<E>
  readonly seen: ChangelogSeen
}): ReadonlyArray<E> => {
  const ids = new Set(seen.entryIds)
  return entries.filter((entry) => !ids.has(entry.id))
}

/** Whether any of the given ids is unacknowledged; drives unread dots and badges. */
export const hasUnseen = ({
  entryIds,
  seen,
}: {
  readonly entryIds: ReadonlyArray<string>
  readonly seen: ChangelogSeen
}): boolean => {
  const ids = new Set(seen.entryIds)
  return entryIds.some((id) => !ids.has(id))
}

/**
 * Marks the changelog visited and acknowledges `entryIds`. The union keeps acknowledgements
 * across rollbacks and non-linear build membership; existing order is preserved.
 */
export const acknowledgeEntryIds = ({
  entryIds,
  seen,
}: {
  readonly entryIds: ReadonlyArray<string>
  readonly seen: ChangelogSeen
}): ChangelogSeen => ({
  visited: true,
  entryIds: [...new Set([...seen.entryIds, ...entryIds])],
})

/** Merges two cursors (e.g. two tabs that acknowledged concurrently) without losing either. */
export const mergeSeen = ({
  left,
  right,
}: {
  readonly left: ChangelogSeen
  readonly right: ChangelogSeen
}): ChangelogSeen => ({
  visited: left.visited || right.visited,
  entryIds: [...new Set([...left.entryIds, ...right.entryIds])],
})

/**
 * How a reader sees one list. A first visit never claims a "since you last looked" diff; a
 * returning reader sees unacknowledged entries first, then the rest. Both keep manifest order.
 */
export type ChangelogGroups<E> =
  | { readonly _tag: 'FirstVisit'; readonly entries: ReadonlyArray<E> }
  | {
      readonly _tag: 'Returning'
      readonly fresh: ReadonlyArray<E>
      readonly recent: ReadonlyArray<E>
    }

/** Groups entries against a baseline cursor. */
export const groupEntries = <E extends { readonly id: string }>({
  entries,
  baseline,
}: {
  readonly entries: ReadonlyArray<E>
  readonly baseline: ChangelogSeen
}): ChangelogGroups<E> => {
  if (baseline.visited === false) return { _tag: 'FirstVisit', entries }
  const ids = new Set(baseline.entryIds)
  const fresh: E[] = []
  const recent: E[] = []
  for (const entry of entries) (ids.has(entry.id) === true ? recent : fresh).push(entry)
  return { _tag: 'Returning', fresh, recent }
}

/** The subset of the Web Storage API the store needs (`localStorage` fits). */
export interface SeenStorage {
  readonly getItem: (key: string) => string | null
  readonly setItem: (key: string, value: string) => void
}

/** One persisted cursor. `read` keeps snapshot identity stable while cursor contents are unchanged. */
export interface ChangelogSeenStore {
  readonly key: string
  readonly read: () => ChangelogSeen
  /** Acknowledges ids, merging with whatever is stored now so concurrent tabs never lose ids. */
  readonly acknowledge: (entryIds: ReadonlyArray<string>) => ChangelogSeen
  /**
   * Notifies on writes through this store and, when the host exposes `storage` events (another
   * tab writing the same `localStorage` key), on external writes. Returns an unsubscribe.
   */
  readonly subscribe: (listener: () => void) => () => void
}

/** Persistence scope, storage backend and optional legacy cursor reader. */
export interface ChangelogSeenStoreOptions extends ChangelogSeenScope {
  /** Device-local storage; typically `globalThis.localStorage`. */
  readonly storage: SeenStorage
  /**
   * Host-owned reader for an earlier cursor, including any envelope extraction and decoding.
   * Its cursor is merged into reads, never written or removed; the next acknowledgement persists
   * the merged cursor under the current key. Missing values and reader failures are ignored.
   * Equivalent fresh cursor objects do not change the snapshot identity.
   */
  readonly legacy?: (() => ChangelogSeen | undefined) | undefined
}

const decodeSeenJson = Schema.decodeUnknownOption(Schema.fromJsonString(ChangelogSeen))
const encodeSeenJson = Schema.encodeSync(Schema.fromJsonString(ChangelogSeen))

const sameSeen = ({
  left,
  right,
}: {
  readonly left: ChangelogSeen
  readonly right: ChangelogSeen
}): boolean =>
  left.visited === right.visited &&
  left.entryIds.length === right.entryIds.length &&
  left.entryIds.every((id, index) => id === right.entryIds[index])

interface StorageEventLike {
  readonly key: string | null
  readonly storageArea: unknown
}
interface StorageEventTarget {
  readonly addEventListener: (type: 'storage', listener: (event: StorageEventLike) => void) => void
  readonly removeEventListener: (
    type: 'storage',
    listener: (event: StorageEventLike) => void,
  ) => void
}

/**
 * Persists one cursor. Unreadable storage (blocked, quota, private mode) or a corrupt value
 * degrades to {@link initialSeen} for reads and to an in-memory cursor for writes; the changelog
 * stays usable and at worst shows entries as new again.
 */
export const makeSeenStore = ({
  storage,
  legacy,
  ...scope
}: ChangelogSeenStoreOptions): ChangelogSeenStore => {
  const key = seenStorageKey(scope)
  const listeners = new Set<() => void>()
  /** Inputs the current snapshot was derived from; raw is undefined before the first read. */
  let snapshotRaw: string | null | undefined
  let snapshotLegacy: ChangelogSeen = initialSeen
  let snapshot: ChangelogSeen = initialSeen
  /** Last acknowledged cursor when storage rejects writes, so this session still remembers. */
  let fallback: ChangelogSeen | undefined

  const getRaw = (): string | null => {
    try {
      return storage.getItem(key)
    } catch {
      return null
    }
  }
  const readLegacy = (): ChangelogSeen => {
    try {
      return legacy?.() ?? initialSeen
    } catch {
      return initialSeen
    }
  }
  /** Compare cursor contents, not callback result identity, for external-store snapshots. */
  const read = (): ChangelogSeen => {
    const raw = getRaw()
    const legacySeen = readLegacy()
    if (raw !== snapshotRaw || sameSeen({ left: legacySeen, right: snapshotLegacy }) === false) {
      snapshotRaw = raw
      snapshotLegacy = legacySeen
      const current =
        raw === null ? initialSeen : Option.getOrElse(decodeSeenJson(raw), () => initialSeen)
      const stored = mergeSeen({ left: current, right: legacySeen })
      const next = fallback === undefined ? stored : mergeSeen({ left: stored, right: fallback })
      if (sameSeen({ left: snapshot, right: next }) === false) snapshot = next
    }
    return snapshot
  }
  const acknowledge = (entryIds: ReadonlyArray<string>): ChangelogSeen => {
    const next = acknowledgeEntryIds({ entryIds: entryIds, seen: read() })
    try {
      storage.setItem(key, encodeSeenJson(next))
      fallback = undefined
    } catch {
      fallback = next
    }
    snapshotRaw = getRaw()
    snapshot = next
    for (const listener of listeners) listener()
    return next
  }
  const subscribe = (listener: () => void): (() => void) => {
    listeners.add(listener)
    const target = globalThis as Partial<StorageEventTarget>
    const onStorage = (event: StorageEventLike) => {
      const relevant = event.key === null || event.key === key
      if (relevant === true && event.storageArea === storage) listener()
    }
    target.addEventListener?.('storage', onStorage)
    return () => {
      listeners.delete(listener)
      target.removeEventListener?.('storage', onStorage)
    }
  }
  return { key, read, acknowledge, subscribe }
}
