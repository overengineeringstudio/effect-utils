import { Schema as S } from 'effect'

import {
  defineApp,
  externalStore,
  type Command,
  type Context,
  type Query,
  type QuerySelection,
  type RefetchCommands,
  type Snapshot,
  type StatePatch,
  type Task,
  type TaskContext as CoreTaskContext,
  type TaskOptions,
  type TasksQuery,
} from '../app.ts'
import {
  asyncQuery as coreAsyncQuery,
  projectedQuery as coreProjectedQuery,
  type AsyncError,
  type AsyncQuery,
  type AsyncValue,
  type ProjectedQuery,
  type SourceInput,
  type SourceValues,
} from '../async.ts'
import type { Control } from '../registry.ts'
import { effectSchemas, type OpSchema, type TaskRef } from '../schema.ts'

export { S }
export { enable } from '../enable.ts'
export { useQuery, useSnapshot, useTask } from '../effect-atom/index.ts'
export type {
  AsyncError,
  AsyncQuery,
  AsyncValue,
  Command,
  CommandContext,
  CommitSource,
  Control,
  Disposable,
  Envelope,
  Identity,
  OpSchema,
  OpSpec,
  Output,
  ProjectedQuery,
  Query,
  QuerySelection,
  Receipt,
  RefetchCommands,
  Snapshot,
  SnapshotEntry,
  SourceInput,
  SourceValues,
  StandardSchemaV1,
  StatePatch,
  StatePort,
  Task,
  TaskOptions,
  TaskRef,
  TaskSelection,
  TasksQuery,
  Transport,
} from '../effect-atom/index.ts'

const schemas = effectSchemas(S)
type Fields = { readonly [key: PropertyKey]: S.ConstraintDecoder<unknown> }
type Model = S.ConstraintDecoder<unknown>
type ActionType<TAction> = TAction extends { type: infer TType extends string } ? TType : never
type InputFor<TAction, TKey> = TAction extends { type: infer TType }
  ? TKey extends TType
    ? Omit<TAction, 'type'>
    : never
  : never
// A command must decode exactly the payload of its corresponding reducer action.
type Checked<TAction, TCommands extends Record<string, Fields>> = {
  [TKey in keyof TCommands]: TKey extends ActionType<TAction>
    ? S.Struct<TCommands[TKey]>['Type'] extends InputFor<TAction, TKey>
      ? InputFor<TAction, TKey> extends S.Struct<TCommands[TKey]>['Type']
        ? Exclude<keyof TCommands[TKey], keyof InputFor<TAction, TKey>> extends never
          ? TCommands[TKey]
          : never
        : never
      : never
    : never
}
type Queries<TState> = Record<
  string,
  readonly [Model, (state: TState) => unknown] | AsyncQuery | ProjectedQuery<TState>
>
type QueryHandles<TQueries> = {
  [TKey in keyof TQueries]: TQueries[TKey] extends AsyncQuery<infer TInput, infer TValue>
    ? Query<AsyncValue<TValue>, TInput>
    : TQueries[TKey] extends ProjectedQuery<infer _TState, infer TInput, infer TValue>
      ? Query<AsyncValue<TValue>, TInput>
      : TQueries[TKey] extends readonly [infer TModel extends Model, unknown]
        ? Query<TModel['Type']>
        : never
} & { tasks: TasksQuery }

/** Reducer task attempt context: pre-task state, base-state commits, refreshes and a stable key. */
export interface ReducerTaskContext<TState, TAction> {
  readonly previous: TState
  /** Committed base state; optimistic overlays are never included. */
  get(): TState
  commit(action: TAction): void
  /** Side-record write that does not acknowledge this task's optimistic overlay. */
  update(action: TAction): void
  refetch: Context<TState>['refetch']
  refetchActive: Context<TState>['refetchActive']
  /** Stable for the attempt and identical retries after failure; fresh after success or changed input. */
  readonly idempotencyKey: string
}

/**
 * Async work for a reducer command. With `optimistic`, the command's action is never committed:
 * `run` commits the confirmed outcome and releases the overlay in that same revision.
 * Without it, the command's action is committed before `run` starts.
 */
export interface ReducerTask<TState, TAction, TInput> {
  optimistic?(input: TInput): StatePatch<TState>
  run(input: TInput, context: ReducerTaskContext<TState, TAction>): unknown | Promise<unknown>
  /** Optional side-effect escape hatch; a returned action is committed to the base state. */
  rollback?(
    input: TInput,
    before: TState,
    error: AsyncError,
    context: ReducerTaskContext<TState, TAction>,
  ): TAction | void | Promise<TAction | void>
  key?(input: TInput): unknown
  /** Overrides the app-level `errors` schema for this task. */
  errors?: Model
}

/** Public reducer binding with schema-inferred query, command, and generated refetch handles. */
export interface ReducerApp<TQueries, TCommands extends Record<string, Fields>> {
  queries: QueryHandles<TQueries>
  commands: {
    [TKey in keyof TCommands]: Command<S.Struct<TCommands[TKey]>['Type']>
  } & RefetchCommands<TQueries>
  control: Control
  snapshot(selections?: readonly QuerySelection[]): Snapshot
  peekSnapshot(selections?: readonly QuerySelection[]): Snapshot
  subscribe(listener: () => void): () => void
  watch(listener: (frame: Snapshot) => void, selections?: readonly QuerySelection[]): () => void
  idle(returnQueries?: readonly QuerySelection[]): Promise<Snapshot & { tasks: Task[] }>
  refetchActive(): readonly TaskRef[]
  dispose(): void
}

/** Validation and schema emission use the binding's Effect namespace. */
// eslint-disable-next-line overeng/named-args -- Preserve the canonical positional asyncQuery API.
export const asyncQuery = <
  TInput extends Model,
  TValue extends Model,
  const TRefetch extends string = never,
>(
  input: TInput,
  value: TValue,
  load: (input: TInput['Type']) => Promise<TValue['Type']>,
  options: { refetch?: TRefetch; errors?: Model; description?: string } = {},
): AsyncQuery<TInput['Type'], TValue['Type']> & { refetch?: TRefetch } =>
  coreAsyncQuery(schemas(input), schemas(value), load, {
    ...(options.refetch !== undefined ? { refetch: options.refetch } : {}),
    ...(options.errors !== undefined ? { errors: schemas(options.errors) } : {}),
    ...(options.description !== undefined ? { description: options.description } : {}),
  }) as AsyncQuery<TInput['Type'], TValue['Type']> & { refetch?: TRefetch }

/** Derive an async query from named sources using the binding's schema namespace. */
// eslint-disable-next-line overeng/named-args -- Preserve the canonical positional projectedQuery API.
export const projectedQuery = <
  TState,
  const TSources extends Record<string, AsyncQuery>,
  TValue = SourceValues<TSources>[keyof TSources],
>(
  sources: TSources,
  select: (state: TState, values: SourceValues<TSources>, input: SourceInput<TSources>) => TValue,
  options: { value?: S.ConstraintDecoder<TValue>; errors?: Model; description?: string } = {},
): ProjectedQuery<TState, SourceInput<TSources>, TValue> & { sources: TSources } => ({
  ...coreProjectedQuery(sources, select, {
    ...(options.value !== undefined ? { value: schemas(options.value) } : {}),
    ...(options.errors !== undefined ? { errors: schemas(options.errors) } : {}),
    ...(options.description !== undefined ? { description: options.description } : {}),
  }),
  sources,
})

/** Bind a reducer and checked action schemas to one committed app-control state owner. */
export const reducerApp = <
  TState,
  TAction,
  const TQueries extends Queries<TState>,
  const TCommands extends Record<string, Fields>,
>(definition: {
  name: string
  initial: TState
  reduce(state: TState, action: TAction): TState
  queries: TQueries
  commands: TCommands & Checked<TAction, TCommands>
  tasks?: {
    [TKey in keyof TCommands]?: ReducerTask<TState, TAction, S.Struct<TCommands[TKey]>['Type']>
  }
  /** Default task error schema, compiled once; a task's own `errors` overrides it. */
  errors?: Model
  warn?: (message: string) => void
}): ReducerApp<TQueries, TCommands> => {
  let state = definition.initial
  let disposed = false
  const commitListeners = new Set<() => void>()
  const commit = (action: TAction): void => {
    if (disposed === true) return
    state = definition.reduce(state, action)
    for (const listener of commitListeners) listener()
  }
  const port = externalStore({
    getState: () => state,
    subscribe: (listener) => {
      commitListeners.add(listener)
      return () => {
        commitListeners.delete(listener)
      }
    },
  })
  const queries = Object.fromEntries(
    Object.entries(definition.queries).map(([name, query]) => [
      name,
      'kind' in query ? query : { schema: schemas(query[0]), select: query[1] },
    ]),
  ) as Record<
    string,
    { schema: OpSchema; select(state: TState): unknown } | AsyncQuery | ProjectedQuery<TState>
  >
  const commands = Object.fromEntries(
    Object.entries(definition.commands).map(([name, fields]) => {
      // Object.entries erases the checked relationship between the key, fields and task input.
      const task = definition.tasks?.[name] as ReducerTask<TState, TAction, unknown> | undefined
      // eslint-disable-next-line overeng/named-args -- Implements the core command callback's positional contract.
      const apply = (_context: Context<TState>, input: unknown): void => {
        commit({ ...Object(input), type: name } as TAction)
      }
      if (task === undefined) return [name, { input: schemas(S.Struct(fields)), run: apply }]
      const context = ({
        ctx,
        before,
      }: {
        ctx: CoreTaskContext<TState>
        before: TState
      }): ReducerTaskContext<TState, TAction> => ({
        previous: before,
        get: () => state,
        commit: (action) => ctx.commit(() => commit(action)),
        update: commit,
        refetch: ctx.refetch,
        refetchActive: ctx.refetchActive,
        idempotencyKey: ctx.idempotencyKey,
      })
      const slots: TaskOptions<TState, unknown> = {
        // An optimistic overlay replaces the committed intent action so failure can simply drop it.
        ...(task.optimistic !== undefined
          ? { optimistic: (input: unknown) => task.optimistic!(input) }
          : { apply }),
        // eslint-disable-next-line overeng/named-args -- Implements the core task callback's positional contract.
        task: (ctx, input, before) => task.run(input, context({ ctx, before })),
        ...(task.rollback !== undefined
          ? {
              // eslint-disable-next-line overeng/named-args -- Implements the core rollback callback's positional contract.
              rollback: async (
                ctx: CoreTaskContext<TState>,
                input: unknown,
                before: TState,
                error: AsyncError,
              ) => {
                const action = await task.rollback!(input, before, error, context({ ctx, before }))
                if (action !== undefined) commit(action)
              },
            }
          : {}),
        ...(task.key !== undefined ? { key: (input: unknown) => task.key!(input) } : {}),
        ...(task.errors !== undefined ? { errors: schemas(task.errors) } : {}),
      }
      return [name, { input: schemas(S.Struct(fields)), ...slots }]
    }),
  )
  const core = defineApp({
    identity: { app: definition.name },
    state: port,
    queries,
    commands,
    ...(definition.errors !== undefined ? { errors: schemas(definition.errors) } : {}),
    ...(definition.warn !== undefined ? { warn: definition.warn } : {}),
  })
  // Restore schema/key relationships after the runtime dictionaries have been assembled.
  return {
    queries: core.queries as QueryHandles<TQueries>,
    commands: core.commands as unknown as ReducerApp<TQueries, TCommands>['commands'],
    control: core.control,
    snapshot: core.snapshot,
    peekSnapshot: core.peekSnapshot,
    subscribe: core.subscribe,
    watch: core.watch,
    idle: core.idle,
    refetchActive: core.refetchActive,
    dispose: () => {
      disposed = true
      core.dispose()
      commitListeners.clear()
    },
  }
}
