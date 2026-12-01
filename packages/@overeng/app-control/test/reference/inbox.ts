import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'

import { AtomApp } from '../../src/effect-atom/index.ts'
import * as D from './domain.ts'

/**
 * Create the conformance Inbox, preserving its three intentional benchmark bugs:
 * badge skew, oldest-first undo, and frozen unread counts rather than corrected behavior.
 */
export const createInbox = () =>
  AtomApp.make('inbox', D.initial(), ({ state, commit }) => {
    const server = D.fakeServer()
    const itemDetail = AtomApp.asyncQuery(D.Id, D.Detail, server.detail, {
      description: 'Fetch server-owned detail.',
      refetch: 'refetchDetail',
      error: D.RemoteError,
    })
    const detailView = AtomApp.projectedQuery(
      { itemDetail },
      (s: D.State, { itemDetail }, input) => ({
        ...itemDetail,
        starred: s.stars[input.id] ?? itemDetail.starred,
      }),
      { description: 'Detail with optimistic stars.' },
    )
    const items = Atom.make((get) => D.visibleItems(get(state))).pipe(
      AtomApp.query(Schema.Array(D.Item)),
    )
    const selection = Atom.make((get) => D.selected(get(state))).pipe(
      AtomApp.query(Schema.NullOr(D.Item)),
    )
    const counts = Atom.make((get) => D.countsOf(get(state))).pipe(AtomApp.query(D.Counts))
    const view = Atom.make((get) => get(state).view).pipe(AtomApp.query(D.View))
    const stars = Atom.make((get) => get(state).stars).pipe(AtomApp.query(D.Stars))
    return {
      queries: { items, selection, counts, view, stars, itemDetail, detailView },
      commands: {
        open: AtomApp.command(D.Id, (input) => commit(D.openItem(input))),
        markUnread: AtomApp.command(D.Id, (input) => commit(D.markUnread(input))),
        archive: AtomApp.command(D.Archive, (input) => commit(D.archive(input))),
        unarchive: AtomApp.command(D.Id, (input) => commit(D.unarchive(input))),
        undo: AtomApp.command(D.Empty, () => commit(D.undo)),
        dismissToast: AtomApp.command(D.Empty, () => commit(D.dismissToast)),
        setFolder: AtomApp.command(Schema.Struct({ folder: D.Folder }), (input) =>
          commit(D.navigation(input)),
        ),
        setFilter: AtomApp.command(Schema.Struct({ filter: D.Filter }), (input) =>
          commit(D.navigation(input)),
        ),
        setTheme: AtomApp.command(Schema.Struct({ theme: D.View.fields.theme }), (input) =>
          commit(D.patchView(input)),
        ),
        setDensity: AtomApp.command(Schema.Struct({ density: D.View.fields.density }), (input) =>
          commit(D.patchView(input)),
        ),
        setSettingsOpen: AtomApp.command(D.Settings, ({ open }) =>
          commit(D.patchView({ settingsOpen: open })),
        ),
        sync: AtomApp.command(D.Empty, {
          apply: () => commit(D.patchView({ syncStatus: 'syncing', syncError: null })),
          task: () => Effect.sleep('1200 millis').pipe(Effect.andThen(commit(D.deliver))),
        }),
        starRemote: AtomApp.command(D.Star, {
          key: (input) => input.id,
          apply: (input) =>
            commit((s) => ({ ...s, stars: { ...s.stars, [input.id]: input.starred } })),
          task: server.star,
          rollback: (input, before) =>
            commit((s) => ({
              ...s,
              stars: { ...s.stars, [input.id]: before.stars[input.id] ?? false },
            })),
          error: D.RemoteError,
        }),
      },
    }
  })
