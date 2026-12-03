import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'

import { AppTask, AtomApp, type Control, type TasksQuery } from '../../src/effect-atom/index.ts'
import type { Snapshot } from '../../src/index.ts'
import * as D from './domain.ts'
import * as P from './probe.ts'

const setStar =
  ({ id, starred }: typeof D.Star.Type) =>
  (s: D.State): D.State => ({ ...s, stars: { ...s.stars, [id]: starred } })
const onProbe =
  (patch: (probe: D.State['probe']) => D.State['probe']) =>
  (s: D.State): D.State => ({ ...s, probe: patch(s.probe) })

/**
 * Create the conformance Inbox, preserving its three intentional benchmark bugs:
 * badge skew, oldest-first undo, and frozen unread counts rather than corrected behavior.
 */
export const createInbox = () => {
  // Assigned after make; observational test probes read these only when their work starts.
  let tasks: TasksQuery
  let control: Control
  let observe: (keys: readonly string[]) => Snapshot
  let subscribe: (listener: () => void) => () => void
  const app = AtomApp.make('inbox', D.initial(), ({ state, commit, update }) => {
    const server = D.fakeServer()
    const itemDetail = AtomApp.asyncQuery(D.Id, D.Detail, server.detail, {
      description: 'Fetch server-owned detail.',
      refetch: 'refetchDetail',
      errors: D.RemoteError,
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
    // Test-only conformance probes; see ./probe.ts for the cross-stack contract.
    const probe = P.probeServer()
    const probeServer = AtomApp.asyncQuery(P.ProbeKey, P.ProbeRecord, probe.fetch, {
      description: 'Test-only gated server record.',
      errors: D.RemoteError,
    })
    const probeView = AtomApp.projectedQuery(
      { probeServer },
      (s: D.State, { probeServer }, { key }) => ({
        key,
        values: [...probeServer.values, ...(s.probe.values[key] ?? [])],
      }),
      { description: 'Test-only server record with optimistic probe values.' },
    )
    const probeQueryFailure = AtomApp.asyncQuery(
      P.ProbeMode,
      D.Detail,
      (input) => Effect.fail(P.probeFailure(input)),
      {
        description: 'Test-only query failing outside its declared errors.',
        errors: D.RemoteError,
      },
    )
    // Resolves once the task is terminal; app.tasks also lists settled tasks no longer latest.
    const probeTaskOutcome = AtomApp.asyncQuery(
      P.ProbeTaskId,
      P.ProbeTaskOutcome,
      ({ taskId }) =>
        Effect.promise(async () => {
          const { promise, resolve } = Promise.withResolvers<typeof P.ProbeTaskOutcome.Type>()
          const check = async () => {
            const listed = (await control.call('app.tasks')) as {
              value: readonly { id: number; status: string }[]
            }
            const task = listed.value.find((entry) => entry.id === taskId)
            if (task?.status === 'done' || task?.status === 'failed')
              resolve({ status: task.status })
          }
          const stop = tasks.subscribe(() => {
            void check()
          })
          try {
            await check()
            return await promise
          } finally {
            stop()
          }
        }),
      { description: 'Test-only barrier resolving when a task is terminal.' },
    )
    const probeState = Atom.make((get) => get(state).probe).pipe(AtomApp.query(P.ProbeState))
    return {
      queries: {
        items,
        selection,
        counts,
        view,
        stars,
        itemDetail,
        detailView,
        probeState,
        probeServer,
        probeView,
        probeQueryFailure,
        probeTaskOutcome,
      },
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
        // The overlay shows intent until the task settles; only server success commits it.
        starRemote: AtomApp.command(D.Star, {
          key: (input) => input.id,
          optimistic: setStar,
          task: (input) => server.star(input).pipe(Effect.andThen(commit(setStar(input)))),
          errors: D.RemoteError,
        }),
        probeRelease: AtomApp.command(
          P.ProbeRelease,
          (input) => Effect.sync(() => probe.release(input)),
          { description: 'Test-only release of one gated probe network call.' },
        ),
        probeSave: AtomApp.command(P.ProbeSave, {
          description: 'Test-only gated keyed optimistic save.',
          key: (input) => input.key,
          optimistic: (input) => onProbe(P.appendValue(input)),
          task: (input, ctx) =>
            // `update` records the attempt without acknowledging the overlay; `commit` acknowledges.
            update(
              onProbe(
                P.appendAttempt({
                  key: input.key,
                  value: input.value,
                  idempotencyKey: ctx.idempotencyKey,
                }),
              ),
            ).pipe(
              Effect.andThen(probe.save(input)),
              Effect.andThen(() =>
                input.refetch === true
                  ? AppTask.refetch(probeServer, { key: input.key }).pipe(Effect.asVoid)
                  : commit(onProbe(P.appendValue(input))),
              ),
            ),
          errors: D.RemoteError,
        }),
        probeSavePair: AtomApp.command(P.ProbeSavePair, {
          description: 'Test-only save with two independently gated child sources.',
          key: (input) => input.key,
          optimistic: (input) =>
            onProbe((s) =>
              P.appendValue({ key: input.otherKey, value: input.value })(P.appendValue(input)(s)),
            ),
          task: (input, ctx) =>
            update(
              onProbe(
                P.appendAttempt({
                  key: input.key,
                  value: input.value,
                  idempotencyKey: ctx.idempotencyKey,
                }),
              ),
            ).pipe(
              Effect.andThen(probe.savePair(input)),
              Effect.andThen(AppTask.refetch(probeServer, { key: input.key })),
              Effect.andThen(AppTask.refetch(probeServer, { key: input.otherKey })),
              Effect.as(null),
            ),
          errors: D.RemoteError,
        }),
        probeReleaseBatch: AtomApp.command(P.ProbeReleaseBatch, {
          description: 'Test-only same-turn releases recording every committed view frame.',
          task: (input) =>
            Effect.promise(async () => {
              const frames: Snapshot[] = []
              const finished = Promise.withResolvers<readonly Snapshot[]>()
              let done = false
              const check = async () => {
                const listed = (await control.call('app.tasks')) as {
                  value: readonly { id: number; status: string }[]
                }
                if (
                  done === false &&
                  input.taskIds.every((id) =>
                    listed.value.some((entry) => entry.id === id && entry.status !== 'pending'),
                  ) === true
                ) {
                  done = true
                  finished.resolve(frames)
                }
              }
              const capture = () => {
                if (done === true) return
                frames.push(observe(input.keys))
                void check().catch(finished.reject)
              }
              const stop = subscribe(capture)
              try {
                frames.push(observe(input.keys))
                await check()
                // No yield between releases: both native continuations become runnable together.
                for (const release of input.releases) probe.release(release)
                return await finished.promise
              } finally {
                stop()
              }
            }),
        }),
        probeTaskFailure: AtomApp.command(P.ProbeMode, {
          description: 'Test-only task failing outside its declared errors.',
          task: (input) => Effect.fail(P.probeFailure(input)),
          errors: D.RemoteError,
        }),
      },
    }
  })
  tasks = app.queries.tasks
  control = app.control
  observe = (keys) => app.peekSnapshot(keys.map((key) => ({ name: 'probeView', input: { key } })))
  subscribe = app.subscribe
  return app
}
