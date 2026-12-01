import { Effect, Schema } from 'effect'

import { AppTask, AtomApp } from './index.ts'

type Equal<TLeft, TRight> =
  (<T>() => T extends TLeft ? 1 : 2) extends <T>() => T extends TRight ? 1 : 2 ? true : false
type Assert<TValue extends true> = TValue

// Each slot captures its own error type, including primitive failures. The binding
// must not erase channels into unknown Effects or require one shared error union.
const detail = AtomApp.asyncQuery(Schema.String, Schema.String, () => Effect.fail(42), {
  refetch: 'refetchDetail',
})
const app = AtomApp.make('typed-errors', 0, () => ({
  queries: { detail },
  commands: {
    save: AtomApp.command(Schema.String, {
      apply: (input) => Effect.fail({ _tag: 'ApplyRejected', input }),
      task: () => Effect.fail('TaskRejected'),
      rollback: () => Effect.fail(42),
    }),
    child: AtomApp.command(Schema.Void, () => AppTask.start(Effect.fail(Symbol('ChildRejected')))),
  },
}))

/** Assert capturing heterogeneous errors preserves command input inference. */
export type SaveInput = Assert<Equal<Parameters<typeof app.commands.save>[0], string>>
/** Assert generic query errors preserve generated refetch command inference. */
export type RefetchInput = Assert<Equal<Parameters<typeof app.commands.refetchDetail>[0], string>>
