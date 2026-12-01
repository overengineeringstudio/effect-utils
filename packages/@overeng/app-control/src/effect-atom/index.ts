import { Cause, Context, Effect, Exit, Fiber, Schema, Scope } from 'effect'
import { Atom, AtomRegistry } from 'effect/reactivity'
import * as React from 'react'

import {
  defineApp,
  type Command,
  type Context as CommandContext,
  type Envelope,
  type Query,
  type QuerySelection,
  type Snapshot,
  type Task,
  type TaskOptions,
  type TasksQuery,
} from '../app.ts'
import {
  asyncQuery,
  projectedQuery,
  type AsyncError,
  type AsyncQuery,
  type ProjectedQuery,
  type SourceInput,
  type SourceValues,
} from '../async.ts'
import { canonical, type Control } from '../registry.ts'
import { effectSchemas, type OpSchema, type Output } from '../schema.ts'
export { enable } from '../enable.ts'
export { TaskRef } from '../schema.ts'
export type {
  AsyncError,
  AsyncQuery,
  AsyncValue,
  ProjectedQuery,
  SourceInput,
  SourceValues,
} from '../async.ts'
export type {
  Command,
  CommitSource,
  Context as CommandContext,
  Envelope,
  Query,
  QuerySelection,
  Receipt,
  RefetchCommands,
  Snapshot,
  SnapshotEntry,
  StatePort,
  Task,
  TaskOptions,
  TaskSelection,
  TasksQuery,
} from '../app.ts'
export type { Control, Disposable, Identity, OpSpec, Transport } from '../registry.ts'
export type { OpSchema, Output, StandardSchemaV1 } from '../schema.ts'
/** Infer a factory's public app contract without exposing its private registry/state types. */
export type AppOf<TFactory extends (...args: never[]) => unknown> = ReturnType<TFactory>

interface TaskService {
  start<TValue, TError>(
    name: string | undefined,
    work: Work<TValue, TError>,
  ): Effect.Effect<{ id: number; name: string }>
  refetch<TInput, TValue>(
    query: AsyncQuery<TInput, TValue>,
    input: TInput,
  ): Effect.Effect<{ id: number; name: string }>
  readonly refetchActive: Effect.Effect<readonly { id: number; name: string }[]>
}
/** Effect service for starting child tasks and refreshing queries within the owning app scope. */
export class AppTask extends Context.Service<AppTask, TaskService>()(
  '@overeng/app-control/effect-atom/AppTask',
) {
  static start<TValue, TError = unknown>(
    ...args: [work: Work<TValue, TError>] | [name: string, work: Work<TValue, TError>]
  ) {
    return Effect.flatMap(AppTask, (service) =>
      args.length === 1 ? service.start(undefined, args[0]) : service.start(args[0], args[1]),
    )
  }
  // eslint-disable-next-line overeng/named-args -- Preserve the public query/input refetch API.
  static refetch<TInput, TValue>(query: AsyncQuery<TInput, TValue>, input: TInput) {
    return Effect.flatMap(AppTask, (service) => service.refetch(query, input))
  }
  static refetchActive() {
    return Effect.flatMap(AppTask, (service) => service.refetchActive)
  }
}
interface AtomQuery<TValue> {
  atom: Atom.Atom<TValue>
  schema: OpSchema<TValue>
  description?: string
}
type Work<TValue = unknown, TError = unknown> = Effect.Effect<TValue, TError, AppTask | Scope.Scope>
type RunWork = <TValue, TError>(work: Work<TValue, TError>) => Promise<TValue>
type RunQuery = <TValue, TError>(
  work: Effect.Effect<TValue, TError, Scope.Scope>,
) => Promise<TValue>
interface CommandExecution<TInput> {
  input: TInput
  run: RunWork
}
type Codec<TValue> = Schema.Codec<TValue, unknown, never, never>
interface EffectQuery<TInput, TValue> extends AsyncQuery<TInput, TValue> {
  runLoad(options: { input: TInput; run: RunQuery }): Promise<TValue>
}
const isEffectQuery = (query: AsyncQuery): query is EffectQuery<unknown, unknown> =>
  'runLoad' in query && typeof query.runLoad === 'function'
interface CommandOptions {
  output?: OpSchema
  description?: string
  error?: Codec<unknown>
}
interface TaskCommand<TInput, TState, TError, TApplyError, TRollbackError> {
  apply(input: TInput): Work<unknown, TApplyError>
  task(input: TInput): Work<unknown, TError>
  rollback?(input: TInput, before: TState, error: AsyncError): Work<unknown, TRollbackError>
  key?(input: TInput): unknown
  error?: Codec<unknown>
  description?: string
}
type CommandSpec<TInput, TState = never, TParsed = TInput> = {
  input: OpSchema<TParsed>
  output?: OpSchema
  description?: string
  errors?: OpSchema
} & (
  | { run(execution: CommandExecution<TInput>): Promise<unknown> }
  | {
      apply(execution: CommandExecution<TInput>): Promise<unknown>
      task(execution: CommandExecution<TInput>): Promise<unknown>
      rollback?(
        execution: CommandExecution<TInput> & { before: TState; error: AsyncError },
      ): Promise<unknown>
      key?(input: TInput): unknown
    }
)
type Specs<TState = never> = Record<string, CommandSpec<never, TState, unknown>>
type QuerySpecs = Record<string, AtomQuery<unknown> | AsyncQuery | ProjectedQuery<never>>
type Inputs<TSpecs extends Specs> = { [TKey in keyof TSpecs]: TSpecs[TKey]['input'] }
type CoreQueries<TQueries extends QuerySpecs> = {
  [TKey in keyof TQueries]: TQueries[TKey] extends AsyncQuery | ProjectedQuery<never>
    ? TQueries[TKey]
    : {
        schema: TQueries[TKey]['schema']
        description?: string
        select(): Output<TQueries[TKey]['schema']>
      }
}
type CoreCommands<TState, TCommands extends Specs<TState>> = {
  [TKey in keyof TCommands]: {
    input: TCommands[TKey]['input']
    description?: string
    output?: OpSchema
    errors?: OpSchema
  } & (
    | {
        run(
          context: CommandContext<TState>,
          input: Output<TCommands[TKey]['input']>,
        ): Promise<unknown>
      }
    | TaskOptions<TState, Output<TCommands[TKey]['input']>>
  )
}

/** Signals that a schema AST comes from an incompatible duplicate Effect installation. */
export class DuplicateEffectError extends Error {
  readonly tag = 'DuplicateEffect'
  constructor() {
    super(
      'Schema belongs to a duplicate Effect installation. Make effect a peer dependency and deduplicate the workspace; alternatively bind AtomApp.withSchemas(theAdopterSchemaNamespace).',
    )
    this.name = 'DuplicateEffectError'
  }
}
const bindAtomApp = (
  api: Pick<typeof Schema, 'toStandardSchemaV1' | 'toJsonSchemaDocument' | 'String'>,
) => {
  const compile = effectSchemas(api)
  const astPrototype: object = Object.getPrototypeOf(Object.getPrototypeOf(api.String.ast))
  const check = ({
    value,
    seen = new WeakSet<object>(),
  }: {
    value: unknown
    seen?: WeakSet<object>
  }): void => {
    if (typeof value !== 'object' || value === null || seen.has(value) === true) return
    if (
      '~effect/Schema' in value &&
      '_tag' in value &&
      Object.prototype.isPrototypeOf.call(astPrototype, value) === false
    )
      throw new DuplicateEffectError()
    seen.add(value)
    for (const [key, child] of Object.entries(value))
      if (key !== 'annotations' && key !== 'context') check({ value: child, seen })
  }
  const schemas = <TValue>(schema: Schema.Codec<TValue, unknown, never, never>) => {
    check({ value: schema.ast })
    return compile(schema)
  }
  return {
    query:
      // eslint-disable-next-line overeng/named-args -- Preserve the canonical positional query API.
      <TValue>(
        schema: Schema.Codec<TValue, unknown, never, never>,
        options?: { description?: string },
      ) =>
        (atom: Atom.Atom<TValue>): AtomQuery<TValue> => ({
          atom,
          schema: schemas(schema),
          ...options,
        }),
    // eslint-disable-next-line overeng/named-args -- Preserve the canonical positional command API.
    command: <
      TInput,
      TState = unknown,
      TError = unknown,
      TApplyError = unknown,
      TRollbackError = unknown,
    >(
      schema: Codec<TInput>,
      handler:
        | ((input: TInput) => Work<unknown, TError>)
        | TaskCommand<TInput, TState, TError, TApplyError, TRollbackError>,
      options?: CommandOptions,
    ): CommandSpec<TInput, TState> => {
      const error = typeof handler === 'function' ? options?.error : handler.error
      const rollback = typeof handler === 'function' ? undefined : handler.rollback
      const metadata = {
        input: schemas(schema),
        ...(options?.output !== undefined ? { output: options.output } : {}),
        ...(error !== undefined ? { errors: schemas(error) } : {}),
      }
      return typeof handler === 'function'
        ? {
            ...metadata,
            ...(options?.description !== undefined && options.description !== ''
              ? { description: options.description }
              : {}),
            run: ({ input, run }) => run(handler(input)),
          }
        : {
            ...metadata,
            apply: ({ input, run }) => run(handler.apply(input)),
            task: ({ input, run }) => run(handler.task(input)),
            ...(rollback !== undefined
              ? {
                  rollback: ({ input, before, error: taskError, run }) =>
                    run(rollback(input, before, taskError)),
                }
              : {}),
            ...(handler.key !== undefined ? { key: handler.key } : {}),
            ...(handler.description !== undefined && handler.description !== ''
              ? { description: handler.description }
              : {}),
          }
    },
    // eslint-disable-next-line overeng/named-args -- Preserve the canonical positional asyncQuery API.
    asyncQuery: <TInput, TValue, const TRefetch extends string = never, TError = unknown>(
      input: Codec<TInput>,
      value: Codec<TValue>,
      loadEffect: (input: TInput) => Effect.Effect<TValue, TError, Scope.Scope>,
      options?: { description?: string; refetch?: TRefetch; error?: Codec<unknown> },
    ): EffectQuery<TInput, TValue> & { refetch?: TRefetch } =>
      ({
        ...asyncQuery(
          schemas(input),
          schemas(value),
          (queryInput) => Effect.runPromise(Effect.scoped(loadEffect(queryInput))),
          {
            ...(options?.description !== undefined && options.description !== ''
              ? { description: options.description }
              : {}),
            ...(options?.refetch !== undefined && options.refetch !== ''
              ? { refetch: options.refetch }
              : {}),
            ...(options?.error !== undefined ? { error: schemas(options.error) } : {}),
          },
        ),
        runLoad: ({ input: queryInput, run }: { input: TInput; run: RunQuery }) =>
          run(loadEffect(queryInput)),
      }) as EffectQuery<TInput, TValue> & { refetch?: TRefetch },
    // eslint-disable-next-line overeng/named-args -- Preserve the canonical positional projectedQuery API.
    projectedQuery: <TState, const TSources extends Record<string, AsyncQuery>, TValue>(
      sources: TSources,
      select: (
        state: TState,
        values: SourceValues<TSources>,
        input: SourceInput<TSources>,
      ) => TValue,
      options?: { value?: Codec<TValue>; description?: string },
    ) =>
      projectedQuery(sources, select, {
        ...(options?.description !== undefined && options.description !== ''
          ? { description: options.description }
          : {}),
        ...(options?.value !== undefined ? { value: schemas(options.value) } : {}),
      }),
    // eslint-disable-next-line overeng/named-args -- Preserve the public name/initial/build factory API.
    make: <TState, const TQueries extends QuerySpecs, const TCommands extends Specs<TState>>(
      name: string,
      initial: TState,
      build: (context: {
        state: Atom.Writable<TState>
        update: (f: (state: TState) => TState) => Effect.Effect<void>
        commit: (f: (state: TState) => TState) => Effect.Effect<void>
        read: <TValue>(atom: Atom.Atom<TValue>) => TValue
      }) => { queries: TQueries; commands: TCommands },
    ) => {
      const registry = AtomRegistry.make()
      const scope = Scope.makeUnsafe()
      const state = Atom.make(initial).pipe(Atom.keepAlive)
      registry.get(state)
      // Apply/rollback use update; task writes use commit. Both share the same state owner.
      const commit = (f: (state: TState) => TState): Effect.Effect<void> =>
        Effect.sync(() => registry.update(state, f))
      const definition = build({
        state,
        update: commit,
        commit,
        read: (atom) => registry.get(atom),
      })
      const runScoped = async <TValue, TError>(
        effect: Effect.Effect<TValue, TError, Scope.Scope>,
      ) => {
        const fiber = await Effect.runPromise(Effect.forkIn(Effect.scoped(effect), scope))
        const exit = await Effect.runPromiseExit(Fiber.join(fiber))
        if (Exit.isFailure(exit) === true) throw Cause.squash(exit.cause)
        return exit.value
      }
      const scoped = <TValue, TError>({
        effect,
        service,
      }: {
        effect: Work<TValue, TError>
        service: TaskService
      }) => runScoped(effect.pipe(Effect.provideService(AppTask, service)))
      // Clone loaders per app: a reusable descriptor must not borrow another app's scope.
      const loaders = new Map<AsyncQuery, AsyncQuery>()
      const bindLoader = (query: AsyncQuery): AsyncQuery => {
        const existing = loaders.get(query)
        if (existing !== undefined) return existing
        const runLoad = isEffectQuery(query) === true ? query.runLoad : undefined
        const bound =
          runLoad !== undefined
            ? { ...query, load: (input: unknown) => runLoad({ input, run: runScoped }) }
            : query
        loaders.set(query, bound)
        return bound
      }
      const serviceFor = (context: CommandContext<TState>): TaskService => ({
        // eslint-disable-next-line overeng/named-args -- Implements AppTask's existing positional service contract.
        start: (taskName, work) =>
          Effect.sync(() =>
            taskName === undefined
              ? context.task(() => scoped({ effect: work, service: serviceFor(context) }))
              : context.task(taskName, () =>
                  scoped({ effect: work, service: serviceFor(context) }),
                ),
          ),
        // eslint-disable-next-line overeng/named-args -- Implements AppTask's existing positional service contract.
        refetch: (query, input) => Effect.sync(() => context.refetch(bindLoader(query), input)),
        refetchActive: Effect.sync(() => context.refetchActive()),
      })
      // Object entries erase keys; mapped declarations restore only those keys, not runtime values.
      const queries = Object.fromEntries(
        Object.entries(definition.queries).map(([queryName, query]) => [
          queryName,
          'atom' in query
            ? {
                schema: query.schema,
                description: query.description,
                select: () => registry.get(query.atom),
              }
            : query.kind === 'async'
              ? bindLoader(query)
              : {
                  ...query,
                  sources: Object.fromEntries(
                    Object.entries(query.sources).map(([key, source]) => [key, bindLoader(source)]),
                  ),
                },
        ]),
      ) as CoreQueries<TQueries>
      const commands = Object.fromEntries(
        Object.entries(definition.commands).map(([commandName, command]) => {
          const rollback = 'rollback' in command ? command.rollback : undefined
          return [
            commandName,
            {
              input: command.input,
              ...(command.description !== undefined && command.description !== ''
                ? { description: command.description }
                : {}),
              ...(command.output !== undefined ? { output: command.output } : {}),
              ...(command.errors !== undefined ? { errors: command.errors } : {}),
              ...('run' in command
                ? {
                    // eslint-disable-next-line overeng/named-args -- Implements the core command callback's positional contract.
                    run: (context: CommandContext<TState>, input: never) =>
                      command.run({
                        input,
                        run: (effect) => scoped({ effect, service: serviceFor(context) }),
                      }),
                  }
                : {
                    // eslint-disable-next-line overeng/named-args -- Implements the core apply callback's positional contract.
                    apply: (context: CommandContext<TState>, input: never) =>
                      command.apply({
                        input,
                        run: (effect) => scoped({ effect, service: serviceFor(context) }),
                      }),
                    // eslint-disable-next-line overeng/named-args -- Implements the core task callback's positional contract.
                    task: (context: CommandContext<TState>, input: never) =>
                      command.task({
                        input,
                        run: (effect) => scoped({ effect, service: serviceFor(context) }),
                      }),
                    ...(rollback !== undefined
                      ? {
                          // eslint-disable-next-line overeng/named-args -- Implements the core rollback callback's positional contract.
                          rollback: (
                            context: CommandContext<TState>,
                            input: never,
                            before: TState,
                            error: AsyncError,
                          ) =>
                            rollback({
                              input,
                              before,
                              error,
                              run: (effect) => scoped({ effect, service: serviceFor(context) }),
                            }),
                        }
                      : {}),
                    ...(command.key !== undefined ? { key: command.key } : {}),
                  }),
            },
          ]
        }),
      ) as CoreCommands<TState, TCommands>
      const app = defineApp<TState, CoreQueries<TQueries>, Inputs<TCommands>>({
        identity: { app: name },
        state: {
          get: () => registry.get(state),
          subscribeCommits: (listener) => registry.subscribe(state, listener),
        },
        queries,
        commands,
      })
      const control: Control = app.control
      let closed = false
      const close = async () => {
        if (closed === true) return
        closed = true
        app.dispose()
        await Effect.runPromise(Scope.close(scope, Exit.void))
        registry.dispose()
      }
      return {
        ...app,
        control,
        close,
        dispose: () => {
          void close()
        },
      }
    },
  }
}
/** Schema-aware atom app constructors, optionally bound to the adopter's Effect installation. */
export const AtomApp = { ...bindAtomApp(Schema), withSchemas: bindAtomApp }

/** Subscribe to committed envelopes only; the raw registry never escapes into UI code. */
export function useQuery(query: TasksQuery): Envelope<readonly Task[]>
export function useQuery<TValue, TInput = void>(
  query: Query<TValue, TInput>,
  ...args: [TInput] extends [void] ? [] : [input: TInput]
): Envelope<TValue>
export function useQuery<TValue, TInput = void>(
  query: Query<TValue, TInput>,
  ...args: [TInput] extends [void] ? [] : [input: TInput]
): Envelope<TValue> {
  const cached = React.useRef<
    { key: string; query: Query<TValue, TInput>; envelope: Envelope<TValue> } | undefined
  >(undefined)
  const key = canonical(args)
  const snapshot = () => {
    const next = query.peek(...args)
    if (
      cached.current === undefined ||
      cached.current.key !== key ||
      cached.current.query !== query ||
      cached.current.envelope.revision !== next.revision
    )
      cached.current = { key, query, envelope: next }
    return cached.current.envelope
  }
  // Retain the subscribed input identity while its structural key remains unchanged.
  const subscription = React.useRef({ key, args })
  if (subscription.current.key !== key) subscription.current = { key, args }
  const stableArgs = subscription.current.args
  const subscribe = React.useCallback(
    (listener: () => void) => query.subscribe(listener, stableArgs[0]),
    [query, stableArgs],
  )
  return React.useSyncExternalStore(subscribe, snapshot, snapshot)
}

interface SnapshotSource {
  peekSnapshot(selections?: readonly QuerySelection[]): Snapshot
  watch(listener: (frame: Snapshot) => void, selections?: readonly QuerySelection[]): () => void
}

/** Read all selected queries from one committed revision. */
// eslint-disable-next-line overeng/named-args -- Preserve the public app/selections hook API.
export const useSnapshot = (
  app: SnapshotSource,
  selections?: readonly QuerySelection[],
): Snapshot => {
  const key = canonical(selections)
  const cached = React.useRef<{ app: SnapshotSource; key: string; frame: Snapshot } | undefined>(
    undefined,
  )
  const snapshot = () => {
    const next = app.peekSnapshot(selections)
    if (
      cached.current === undefined ||
      cached.current.app !== app ||
      cached.current.key !== key ||
      cached.current.frame.revision !== next.revision
    )
      cached.current = { app, key, frame: next }
    return cached.current.frame
  }
  const subscription = React.useRef({ key, selections })
  if (subscription.current.key !== key) subscription.current = { key, selections }
  const stableSelections = subscription.current.selections
  const subscribe = React.useCallback(
    (listener: () => void) => app.watch(listener, stableSelections),
    [app, stableSelections],
  )
  return React.useSyncExternalStore(subscribe, snapshot, snapshot)
}

/** The most recent task outcome for this command and structural single-flight key. */
// eslint-disable-next-line overeng/named-args -- Preserve the public command/key hook API.
export const useTask = <TInput>(command: Command<TInput>, key?: unknown): Task | undefined => {
  const selection = canonical(key)
  const cached = React.useRef<
    { command: Command<TInput>; key: string; envelope: Envelope<Task | undefined> } | undefined
  >(undefined)
  const snapshot = () => {
    const next = command.task(key)
    if (
      cached.current === undefined ||
      cached.current.command !== command ||
      cached.current.key !== selection ||
      cached.current.envelope.revision !== next.revision
    )
      cached.current = { command, key: selection, envelope: next }
    return cached.current.envelope
  }
  return React.useSyncExternalStore(command.subscribe, snapshot, snapshot).value
}
