import { Effect, Schema } from 'effect'

import type * as Core from '../index.ts'
import type * as Reducer from '../react/index.ts'
import type {
  Command,
  Control,
  Envelope,
  Query,
  QuerySelection,
  Receipt,
  Snapshot,
  SnapshotEntry,
  StatePatch,
  Task,
  TaskContext,
  TasksQuery,
} from './index.ts'
import { AppTask, AtomApp, type AppOf } from './index.ts'

/** Factory declarations must remain expressible through canonical public entrypoints. */
export const makeTypedErrorApp = () =>
  AtomApp.make('typed-errors', 0, () => ({
    queries: { detail },
    commands: {
      save: AtomApp.command(Schema.String, {
        apply: (input) => Effect.fail({ _tag: 'ApplyRejected', input }),
        task: () => Effect.fail('TaskRejected'),
        rollback: () => Effect.fail(42),
      }),
      child: AtomApp.command(Schema.Void, () =>
        AppTask.start(Effect.fail(Symbol('ChildRejected'))),
      ),
    },
  }))
/** Optimistic patches infer state; state-agnostic commands must not constrain the app state. */
export const makeOverlayApp = () =>
  AtomApp.make('overlay', { count: 0 }, ({ commit }) => ({
    queries: {},
    commands: {
      bump: AtomApp.command(Schema.Finite, {
        optimistic: (by) => (s: { count: number }) => ({ count: s.count + by }),
        task: (by, ctx) =>
          commit((s) => ({ count: s.count + by })).pipe(Effect.as(ctx.idempotencyKey)),
      }),
      ping: AtomApp.command(Schema.Void, { task: () => Effect.void }),
    },
    errors: Schema.TaggedStruct('Failed', { message: Schema.String }),
  }))
type Equal<TLeft, TRight> =
  (<T>() => T extends TLeft ? 1 : 2) extends <T>() => T extends TRight ? 1 : 2 ? true : false
type Assert<TValue extends true> = TValue

// Each slot captures its own error type, including primitive failures. The binding
// must not erase channels into unknown Effects or require one shared error union.
const detail = AtomApp.asyncQuery(Schema.String, Schema.String, () => Effect.fail(42), {
  refetch: 'refetchDetail',
})
const app = makeTypedErrorApp()

/** Assert capturing heterogeneous errors preserves command input inference. */
export type SaveInput = Assert<Equal<Parameters<typeof app.commands.save>[0], string>>
/** Assert generic query errors preserve generated refetch command inference. */
export type RefetchInput = Assert<Equal<Parameters<typeof app.commands.refetchDetail>[0], string>>

type PublicContracts = [
  Command<string>,
  Control,
  Envelope<number>,
  Query<number>,
  QuerySelection,
  Receipt,
  Snapshot,
  SnapshotEntry,
  Task,
  TasksQuery,
]
/** Assert all inferred contracts are public from the core entrypoint. */
export type CoreContracts = Assert<
  Equal<
    PublicContracts,
    [
      Core.Command<string>,
      Core.Control,
      Core.Envelope<number>,
      Core.Query<number>,
      Core.QuerySelection,
      Core.Receipt,
      Core.Snapshot,
      Core.SnapshotEntry,
      Core.Task,
      Core.TasksQuery,
    ]
  >
>
/** Assert reducer factories share the same publicly nameable contracts. */
export type ReducerContracts = Assert<
  Equal<
    PublicContracts,
    [
      Reducer.Command<string>,
      Reducer.Control,
      Reducer.Envelope<number>,
      Reducer.Query<number>,
      Reducer.QuerySelection,
      Reducer.Receipt,
      Reducer.Snapshot,
      Reducer.SnapshotEntry,
      Reducer.Task,
      Reducer.TasksQuery,
    ]
  >
>
/** Assert overlay contracts are the canonical core types, not binding-local copies. */
export type OverlayContracts = Assert<
  Equal<
    [StatePatch<number>, TaskContext<number>],
    [Core.StatePatch<number>, Core.TaskContext<number>]
  >
>

/** Assert overlay commands keep input inference alongside state-agnostic commands. */
export type OverlayInput = Assert<
  Equal<Parameters<AppOf<typeof makeOverlayApp>['commands']['bump']>[0], number>
>
