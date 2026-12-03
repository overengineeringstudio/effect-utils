import type { Command, Envelope, Snapshot, Task, TasksQuery } from '../app.ts'
import type { AsyncValue, ProjectedQuery } from '../async.ts'
import {
  asyncQuery,
  projectedQuery,
  reducerApp,
  S,
  useQuery,
  useSnapshot,
  useTask,
  type ReducerTask,
  type ReducerTaskContext,
  type StatePatch,
} from './index.ts'

type Equal<TLeft, TRight> =
  (<T>() => T extends TLeft ? 1 : 2) extends <T>() => T extends TRight ? 1 : 2 ? true : false
type Assert<TValue extends true> = TValue

type Action = { type: 'add'; amount: number } | { type: 'noop' }
const detail = asyncQuery(S.Struct({ id: S.String }), S.Finite, async (input) => input.id.length, {
  description: 'Read detail.',
  refetch: 'refetchDetail',
})
const rendered = projectedQuery(
  { detail },
  (state: number, values, input) => state + values.detail + input.id.length,
  { description: 'Render detail.' },
)
const label = projectedQuery(
  { detail },
  (_state: number, values, input) => `${input.id}:${values.detail}`,
  { value: S.String, description: 'Render label.' },
)
const app = reducerApp({
  name: 'typing-counter',
  initial: 0,
  reduce: (state: number, action: Action) =>
    action.type === 'add' ? state + action.amount : state,
  queries: { value: [S.Finite, (state: number) => state], detail, rendered, label },
  commands: { add: { amount: S.Finite }, noop: {} },
  errors: S.TaggedStruct('Rejected', { message: S.String }),
  tasks: {
    add: {
      optimistic: (input) => (state) => state + input.amount,
      // eslint-disable-next-line overeng/named-args -- Implements the public positional reducer task contract.
      run: async (_input, { idempotencyKey }) => idempotencyKey,
      errors: S.TaggedStruct('Conflict', { message: S.String, current: S.Finite }),
    },
  },
  warn: () => {},
})

/** Assert reducer task attempts expose a required string idempotency key. */
export type TaskIdempotencyKey = Assert<
  Equal<ReducerTaskContext<number, Action>['idempotencyKey'], string>
>
/** Assert optimistic reducer intents are canonical state patches, not actions. */
export type OptimisticPatch = Assert<
  Equal<
    ReturnType<NonNullable<ReducerTask<number, Action, { readonly amount: number }>['optimistic']>>,
    StatePatch<number>
  >
>

// Schema fields, not unknown/any, reach callable command and query handles.
/** Assert callable commands infer their required schema fields. */
export type AddInput = Assert<
  Equal<Parameters<typeof app.commands.add>[0], { readonly amount: number }>
>
/** Assert explicit invocation retains the same command input type. */
export type AddInvokeInput = Assert<
  Equal<Parameters<typeof app.commands.add.invoke>[0], { readonly amount: number }>
>
/** Assert command inputs reject fields with an incompatible value type. */
export type RejectWrongField = Assert<
  Equal<{ amount: string } extends Parameters<typeof app.commands.add>[0] ? true : false, false>
>
/** Assert command inputs reject omitted required fields. */
export type RejectMissingField = Assert<
  Equal<{} extends Parameters<typeof app.commands.add>[0] ? true : false, false>
>
/** Assert command registration preserves names alongside generated refetch commands. */
export type CommandNames = Assert<
  Equal<Exclude<keyof typeof app.commands, 'refetchDetail'>, 'add' | 'noop'>
>
/** Assert asynchronous query handles require their schema-derived input. */
export type DetailInput = Assert<
  Equal<Parameters<typeof app.queries.detail.get>, [input: { readonly id: string }]>
>
/** Assert projected queries inherit their source query input. */
export type ProjectedInput = Assert<
  Equal<Parameters<typeof app.queries.rendered.get>, [input: { readonly id: string }]>
>
/** Assert synchronous query handles require no input argument. */
export type SyncInput = Assert<Equal<Parameters<typeof app.queries.value.get>, []>>
/** Assert synchronous query results retain their value envelope. */
export type SyncValue = Assert<Equal<ReturnType<typeof app.queries.value.get>, Envelope<number>>>
/** Assert asynchronous query results retain their typed lifecycle value. */
export type DetailValue = Assert<
  Equal<ReturnType<typeof app.queries.detail.get>, Envelope<AsyncValue<number>>>
>
/** Assert projected query results infer the projection's numeric value. */
export type ProjectedValue = Assert<
  Equal<ReturnType<typeof app.queries.rendered.get>, Envelope<AsyncValue<number>>>
>
/** Assert explicit projection schemas retain their string output. */
export type OverrideValue = Assert<
  Equal<ReturnType<typeof app.queries.label.get>, Envelope<AsyncValue<string>>>
>
/** Assert source inference preserves projection state, input, and value types. */
export type SourceInference = Assert<
  typeof rendered extends ProjectedQuery<number, { readonly id: string }, number> ? true : false
>
/** Assert generated refetch commands inherit the source query input. */
export type RefetchInput = Assert<
  Equal<Parameters<typeof app.commands.refetchDetail>[0], { readonly id: string }>
>
/** Assert snapshot calls return the public frame contract. */
export type SnapshotArray = Assert<Equal<ReturnType<typeof app.snapshot>, Snapshot>>
/** Assert the built-in tasks query retains its specialized handle. */
export type TasksHandle = Assert<Equal<typeof app.queries.tasks, TasksQuery>>
/** Assert command task lookup returns an optional task inside an envelope. */
export type TaskOutcome = Assert<
  Equal<ReturnType<typeof app.commands.add.task>, Envelope<Task | undefined>>
>

// Function bodies check hook inference without rendering React or invoking hooks.
const useReadBindings = () => ({
  query: useQuery(app.queries.rendered, { id: 'one' }),
  frame: useSnapshot(app),
  task: useTask(app.commands.add),
})
/** Assert query hooks preserve the query's asynchronous numeric result. */
export type QueryHook = Assert<
  Equal<ReturnType<typeof useReadBindings>['query'], Envelope<AsyncValue<number>>>
>
/** Assert snapshot hooks return the public frame contract. */
export type SnapshotHook = Assert<Equal<ReturnType<typeof useReadBindings>['frame'], Snapshot>>
/** Assert task hooks return a task or undefined without an envelope. */
export type TaskHook = Assert<Equal<ReturnType<typeof useReadBindings>['task'], Task | undefined>>
/** Assert reducer-backed command handles satisfy the public command contract. */
export type CommandContract = Assert<
  typeof app.commands.add extends Command<{ readonly amount: number }> ? true : false
>

// Instantiate the public definition contract to reject invalid registrations
// without suppressing diagnostics or running another compiler inside Vitest.
type SyncQueries = { value: readonly [typeof S.Finite, (state: number) => number] }
type UnknownCommand = Parameters<
  typeof reducerApp<number, Action, SyncQueries, { missing: {} }>
>[0]['commands']['missing']
type WrongSchema = Parameters<
  typeof reducerApp<number, Action, SyncQueries, { add: { amount: typeof S.String } }>
>[0]['commands']['add']
type MissingSchema = Parameters<
  typeof reducerApp<number, Action, SyncQueries, { add: {} }>
>[0]['commands']['add']
type ExtraSchema = Parameters<
  typeof reducerApp<
    number,
    Action,
    SyncQueries,
    { add: { amount: typeof S.Finite; extra: typeof S.Boolean } }
  >
>[0]['commands']['add']
/** Assert registration rejects commands absent from the action union. */
export type RejectUnknownCommand = Assert<Equal<UnknownCommand, never>>
/** Assert registration rejects schemas incompatible with the action field type. */
export type RejectWrongSchema = Assert<Equal<WrongSchema, never>>
/** Assert registration rejects schemas missing a required action field. */
export type RejectMissingSchema = Assert<Equal<MissingSchema, never>>
/** Assert registration rejects schemas with fields absent from the action. */
export type RejectExtraSchema = Assert<Equal<ExtraSchema, never>>
