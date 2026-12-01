import { Schema } from 'effect'

import {
  asyncError,
  type AsyncQuery,
  type AsyncValue,
  type AsyncError,
  type ProjectedQuery,
} from './async.ts'
import { ControlError, decode, type JsonDocument } from './protocol.ts'
import { Control, canonical, type Identity } from './registry.ts'
import {
  Empty,
  Null,
  TaskRef,
  description,
  documentSchema,
  parse,
  parseSync,
  type OpSchema,
  type Output,
} from './schema.ts'

/** Fires only after a data-layer commit and its projections are visible, including independent writers. */
export interface CommitSource {
  subscribeCommits(listener: () => void): () => void
}
/** Readable committed state with projection-visible commit notifications. */
export interface StatePort<TState> extends CommitSource {
  get(): TState
}
/** Command execution services for state access, tasks and async refetches. */
export interface Context<TState> {
  state: StatePort<TState>
  task(work: () => Promise<unknown>): TaskRef
  task(name: string, work: () => Promise<unknown>): TaskRef
  refetch<TInput, TValue>(query: AsyncQuery<TInput, TValue>, input: TInput): TaskRef
  refetchActive(): readonly TaskRef[]
}
/** Query value paired with the app's committed revision. */
export interface Envelope<TValue = unknown> {
  value: TValue
  revision: number
}
/** Query name and optional input selected for a snapshot. */
export type QuerySelection = string | { readonly name: string; readonly input?: unknown }
/** One normalized query selection and its captured value. */
export interface SnapshotEntry {
  name: string
  input: unknown
  value: unknown
}
/** Query values captured at one committed revision. */
export interface Snapshot {
  revision: number
  queries: SnapshotEntry[]
}
/** Typed local query handle with commit notifications. */
export interface Query<TValue, TInput = void> {
  get(...args: [TInput] extends [void] ? [] : [input: TInput]): Envelope<TValue>
  /** Read without starting loaders or publishing commits; subscriptions activate sources. */
  peek(...args: [TInput] extends [void] ? [] : [input: TInput]): Envelope<TValue>
  subscribe(listener: () => void, input?: TInput): () => void
}
/** Command result together with requested post-command query values. */
export interface Receipt extends Snapshot {
  result: unknown
}
/** Observable task lifecycle and optional command receipt. */
export interface Task extends TaskRef {
  command?: string
  key?: unknown
  input?: unknown
  status: 'pending' | 'done' | 'failed'
  result?: unknown
  error?: AsyncError
  receipt?: Receipt
}
/** Latest-task lookup by command and optional task key. */
export interface TaskSelection {
  command: string
  key?: unknown
}
/** Local task collection and keyed latest-task query handle. */
export interface TasksQuery {
  get(): Envelope<readonly Task[]>
  get(selection: TaskSelection): Envelope<Task | undefined>
  peek(): Envelope<readonly Task[]>
  peek(selection: TaskSelection): Envelope<Task | undefined>
  subscribe(listener: () => void): () => void
}
/** Typed command handle sharing invocation and task state with the wire surface. */
export interface Command<TInput> {
  (input: TInput, options?: { returnQueries?: readonly QuerySelection[] }): Promise<Receipt>
  invoke(input: TInput, options?: { returnQueries?: readonly QuerySelection[] }): Promise<Receipt>
  task(key?: unknown): Envelope<Task | undefined>
  subscribe(listener: () => void): () => void
}
type RefetchCommand<TQuery> = TQuery extends AsyncQuery<infer TInput, unknown> & {
  refetch?: infer TName extends string
}
  ? string extends TName
    ? {}
    : { [TKey in TName]: Command<TInput> }
  : TQuery extends ProjectedQuery<infer _TState, unknown, unknown> & { sources: infer TSources }
    ? RefetchCommand<TSources[keyof TSources]>
    : never
type Intersect<TUnion> = (TUnion extends unknown ? (value: TUnion) => void : never) extends (
  value: infer TIntersection,
) => void
  ? TIntersection
  : never
/** Generated refetch command handles inferred from direct and projected sources. */
export type RefetchCommands<TQueries> = [RefetchCommand<TQueries[keyof TQueries]>] extends [never]
  ? {}
  : Intersect<RefetchCommand<TQueries[keyof TQueries]>>
/** Optimistic task lifecycle, rollback and keyed single-flight policy. */
export interface TaskOptions<TState, TInput> {
  apply?(ctx: Context<TState>, input: TInput): unknown | Promise<unknown>
  task(ctx: Context<TState>, input: TInput, before: TState): unknown | Promise<unknown>
  rollback?(
    ctx: Context<TState>,
    input: TInput,
    before: TState,
    error: AsyncError,
  ): unknown | Promise<unknown>
  key?(input: TInput): unknown
  errors?: OpSchema
}
type QuerySpec<TState> =
  | { kind?: 'sync'; schema: OpSchema; description?: string; select(state: TState): unknown }
  | AsyncQuery
  | ProjectedQuery<TState>
type Inputs = Record<string, OpSchema>
type CommandSpec<TState, TInput, TSchema extends OpSchema = OpSchema<TInput>> = {
  input?: TSchema
  description?: string
  output?: OpSchema
  errors?: OpSchema
  effect?: 'write' | 'destructive'
  refetches?: string
} & (
  | { run(ctx: Context<TState>, input: TInput): unknown | Promise<unknown> }
  | TaskOptions<TState, TInput>
)
type Commands<TState, TInputs extends Inputs> = {
  [TKey in keyof TInputs]: CommandSpec<TState, Output<TInputs[TKey]>, TInputs[TKey]>
}
const revisionSchema: JsonDocument = { type: 'integer', minimum: 0 }
const envelope = (value: JsonDocument): JsonDocument => ({
  type: 'object',
  additionalProperties: false,
  properties: { value, revision: revisionSchema },
  required: ['value', 'revision'],
})
const receipt = (output: OpSchema) =>
  documentSchema({
    type: 'object',
    additionalProperties: false,
    required: ['result', 'revision', 'queries'],
    properties: {
      result: output.jsonSchema(),
      revision: revisionSchema,
      queries: {
        type: 'array',
        items: {
          type: 'object',
          additionalProperties: false,
          properties: { name: { type: 'string' }, input: {}, value: {} },
          required: ['name', 'input', 'value'],
        },
      },
    },
  })
const Selection = Schema.Union([
  Schema.String,
  Schema.Struct({ name: Schema.String, input: Schema.optional(Schema.Unknown) }),
])
const Invoke = Schema.Struct({
  name: Schema.String,
  input: Schema.optional(Schema.Unknown),
  returnQueries: Schema.optional(Schema.Array(Selection)),
})
const SnapshotParams = Schema.Struct({ queries: Schema.optional(Schema.Array(Selection)) })

const taskKey = ({ name, key }: { name: string; key: unknown }) => canonical([name, key])
/** One definition owns local handles, serialized commands, committed query frames and the wire surface. */
export const defineApp = <
  TState,
  const TQueries extends Record<string, QuerySpec<TState>>,
  const TInputs extends Inputs,
>(definition: {
  identity: Identity
  state: StatePort<TState>
  queries: TQueries
  commands: Commands<TState, TInputs>
  warn?: (message: string) => void
}) => {
  const listeners = new Set<() => void>()
  const subscribe = (listener: () => void) => {
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  }
  let projections = new Map<string, Envelope>()
  let committedState = definition.state.get()
  const asyncSources = new Map<AsyncQuery, { id: number; name: string }>()
  for (const [name, query] of Object.entries(definition.queries))
    if (query.kind === 'async' && asyncSources.has(query) === false)
      asyncSources.set(query, { id: asyncSources.size, name })
  for (const [name, query] of Object.entries(definition.queries))
    if (query.kind === 'projected') {
      for (const [key, source] of Object.entries(query.sources))
        if (asyncSources.has(source) === false)
          asyncSources.set(source, { id: asyncSources.size, name: `${name}.${key}` })
    }
  const commands: Record<string, CommandSpec<TState, unknown>> = { ...definition.commands }
  for (const [query, source] of asyncSources)
    if (query.refetch !== undefined && query.refetch !== '') {
      if (commands[query.refetch] !== undefined)
        throw new ControlError('InvalidInput', `Duplicate generated command: ${query.refetch}`)
      commands[query.refetch] = {
        input: query.input,
        output: TaskRef,
        refetches: source.name,
        description: `Refetch ${source.name}.`,
        // eslint-disable-next-line overeng/named-args -- Implements the shared positional command callback contract.
        run: (ctx, input) => ctx.refetch(query, input),
      }
    }
  if ('tasks' in definition.queries)
    throw new ControlError('InvalidInput', 'The tasks query name is reserved')
  const tasks = new Map<number, Task>()
  const latest = new Map<string, Task>()
  const recent = new Map<number, Task>()
  const retainSettled = (task: Task) => {
    recent.set(task.id, task)
    if (recent.size <= 100) return
    const oldest = recent.values().next().value!
    recent.delete(oldest.id)
    if (latest.get(taskKey({ name: oldest.command ?? oldest.name, key: oldest.key })) !== oldest)
      tasks.delete(oldest.id)
  }
  const flights = new Map<string, Task>()
  const asyncCache = new Map<
    string,
    { value: AsyncValue<unknown>; published: AsyncValue<unknown>; ref?: TaskRef; pending: boolean }
  >()
  const active = new Map<string, { query: AsyncQuery; input: unknown; count: number }>()
  const pending = new Set<Promise<void>>()
  let taskId = 0,
    revision = 0
  let disposed = false,
    commandActive = false,
    dirty = false
  let executingCommand: string | undefined
  let tail = Promise.resolve()
  const taskValues = () => Array.from(latest.values(), (task) => Object.assign({}, task))
  const refresh = (advance = false) => {
    const nextRevision = advance === true ? revision + 1 : revision
    const state = definition.state.get()
    const frame = new Map<string, Envelope>()
    for (const [name, query] of Object.entries(definition.queries))
      if (query.kind !== 'async' && query.kind !== 'projected')
        frame.set(name, {
          value: parseSync(query.schema, query.select(state)),
          revision: nextRevision,
        })
    for (const entry of asyncCache.values()) entry.published = entry.value
    revision = nextRevision
    projections = frame
    committedState = state
    for (const listener of listeners) listener()
  }
  refresh()
  const unsubscribe = definition.state.subscribeCommits(() => {
    if (commandActive === true) {
      dirty = true
      return
    }
    if (disposed === false) refresh(true)
  })
  const sourceKey = ({ query, input }: { query: AsyncQuery; input: unknown }) => {
    const source = asyncSources.get(query)
    if (source === undefined)
      throw new ControlError('UnknownOp', 'Async source does not belong to this app', -32601)
    return canonical([source.id, input])
  }
  const sourceEntry = ({
    query,
    input,
    activate = true,
  }: {
    query: AsyncQuery
    input: unknown
    activate?: boolean
  }) => {
    const decoded = parseSync(query.input, input)
    const key = sourceKey({ query, input: decoded })
    if (asyncCache.has(key) === false) {
      if (activate === false) {
        const loading = { _tag: 'Loading', stale: false } as const
        return { value: loading, published: loading, pending: false }
      }
      startFetch({ query, input: decoded })
    }
    return asyncCache.get(key)!
  }
  const normalizeSelection = (selection: QuerySelection) => {
    const name = typeof selection === 'string' ? selection : selection.name
    const input = typeof selection === 'string' ? {} : (selection.input ?? {})
    if (name === 'tasks') {
      parseSync(Empty, input)
      return { name, input }
    }
    const query = definition.queries[name]
    if (query === undefined) throw new ControlError('UnknownOp', name, -32601)
    return {
      name,
      input: parseSync(
        query.kind === 'async' || query.kind === 'projected' ? query.input : Empty,
        input,
      ),
    }
  }
  const read = ({
    name,
    input = {},
    activate = true,
  }: {
    name: string
    input?: unknown
    activate?: boolean
  }): Envelope => {
    if (name === 'tasks') return { value: taskValues(), revision }
    const query = definition.queries[name]
    if (query === undefined) throw new ControlError('UnknownOp', name, -32601)
    if (query.kind === 'async')
      return { value: sourceEntry({ query, input, activate }).published, revision }
    if (query.kind === 'projected') {
      const decoded = parseSync(query.input, input)
      const entries = Object.entries(query.sources).map(
        ([sourceName, source]) =>
          [sourceName, sourceEntry({ query: source, input: decoded, activate })] as const,
      )
      const states = Object.fromEntries(
        entries.map(([sourceName, entry]) => [sourceName, entry.published]),
      )
      return {
        value: parseSync(query.schema, query.project(committedState, states, decoded)),
        revision,
      }
    }
    parseSync(Empty, input)
    return projections.get(name)!
  }
  const captureSnapshot = ({
    selections = [...projections.keys()],
    activate,
  }: {
    selections: readonly QuerySelection[] | undefined
    activate: boolean
  }): Snapshot => {
    const selected = selections.map(normalizeSelection)
    // Imperative reads prime every source before capturing one committed frame.
    for (const { name, input } of selected) read({ name, input, activate })
    return {
      revision,
      queries: selected.map(({ name, input }) => ({
        name,
        input,
        value: read({ name, input, activate }).value,
      })),
    }
  }
  const snapshot = (selections?: readonly QuerySelection[]) =>
    captureSnapshot({ selections, activate: true })
  const peekSnapshot = (selections?: readonly QuerySelection[]) =>
    captureSnapshot({ selections, activate: false })
  const reserveTask = ({
    name,
    details = {},
  }: {
    name: string
    details?: Pick<Task, 'command' | 'input' | 'key'>
  }) => {
    parseSync(TaskRef, { id: taskId + 1, name })
    const task: Task = { id: ++taskId, name, ...details, status: 'pending' }
    const key = taskKey({ name: task.command ?? name, key: task.key })
    const previous = latest.get(key)
    if (
      previous !== undefined &&
      previous.status !== 'pending' &&
      recent.has(previous.id) === false
    )
      tasks.delete(previous.id)
    tasks.set(task.id, task)
    latest.set(key, task)
    return task
  }
  const runTask = ({
    task,
    work,
    errors,
  }: {
    task: Task
    work: () => unknown | Promise<unknown>
    errors?: OpSchema | undefined
  }) => {
    let started: Promise<unknown>
    try {
      started = Promise.resolve(work())
    } catch (error) {
      started = Promise.reject(error)
    }
    const completion = started
      .then(
        (result) => {
          task.result = result
          task.status = 'done'
        },
        (error) => {
          if (task.error !== error) task.error = asyncError(error, errors)
          task.status = 'failed'
        },
      )
      .finally(() => {
        pending.delete(completion)
        retainSettled(task)
        const key = taskKey({ name: task.command ?? task.name, key: task.key })
        if (flights.get(key) === task) flights.delete(key)
        if (commandActive === true) dirty = true
        else if (disposed === false) refresh(true)
      })
    pending.add(completion)
  }
  const context: Context<TState> = {
    state: definition.state,
    // eslint-disable-next-line overeng/named-args -- Implements the public positional Context.task overloads.
    task(nameOrWork: string | (() => Promise<unknown>), work?: () => Promise<unknown>) {
      const name = typeof nameOrWork === 'string' ? nameOrWork : executingCommand
      if (name === undefined || name === '')
        throw new ControlError('InvalidInput', 'An unnamed task must start inside a command')
      const task = reserveTask({
        name,
        details:
          executingCommand !== undefined && executingCommand !== ''
            ? { command: executingCommand }
            : {},
      })
      runTask({ task, work: typeof nameOrWork === 'string' ? work! : nameOrWork })
      return { id: task.id, name: task.name }
    },
    // eslint-disable-next-line overeng/named-args -- Implements the public positional Context.refetch contract.
    refetch(query, input) {
      return startFetch({ query, input: parseSync(query.input, input) })
    },
    refetchActive() {
      return [...active.values()].map(({ query, input }) => startFetch({ query, input }))
    },
  }
  const startFetch = ({ query, input }: { query: AsyncQuery; input: unknown }): TaskRef => {
    const key = sourceKey({ query, input })
    const source = asyncSources.get(query)!
    let entry = asyncCache.get(key)
    if (entry?.pending === true) return entry.ref!
    const previous = entry?.value
    const loading: AsyncValue<unknown> =
      previous !== undefined && 'value' in previous
        ? {
            _tag: 'Loading',
            stale: true,
            value: previous.value,
            ...('error' in previous && previous.error !== undefined
              ? { error: previous.error }
              : {}),
          }
        : { _tag: 'Loading', stale: false }
    const task = reserveTask({ name: `${source.name}.fetch`, details: { input, key: input } })
    const ref = { id: task.id, name: task.name }
    if (entry === undefined) {
      entry = { value: loading, published: loading, pending: true, ref }
      asyncCache.set(key, entry)
    } else {
      entry.value = loading
      entry.pending = true
      entry.ref = ref
    }
    if (commandActive === true) dirty = true
    else refresh(true)
    const current = entry
    runTask({
      task,
      work: async () => {
        try {
          const value = await parse(query.valueSchema, await query.load(input))
          current.value = { _tag: 'Success', stale: false, value }
          return value
        } catch (error) {
          const structured = asyncError(error, query.errors)
          current.value =
            'value' in loading
              ? { _tag: 'Failure', stale: true, value: loading.value, error: structured }
              : { _tag: 'Failure', stale: false, error: structured }
          task.error = structured
          throw structured
        } finally {
          current.pending = false
        }
      },
      errors: query.errors,
    })
    return ref
  }
  const enqueue = <TValue>(work: () => Promise<TValue>): Promise<TValue> => {
    const execution = tail.then(work)
    tail = execution.then(
      () => undefined,
      () => undefined,
    )
    return execution
  }
  const invoke = async ({
    name,
    input,
    returnQueries = [],
  }: {
    name: string
    input: unknown
    returnQueries?: readonly QuerySelection[] | undefined
  }): Promise<Receipt> => {
    snapshot(returnQueries)
    const command = commands[name]
    if (command === undefined) throw new ControlError('UnknownOp', name, -32601)
    const decoded = await parse(command.input ?? Empty, input)
    const slots = 'task' in command ? command : undefined
    const key = slots?.key?.(decoded)
    const flightKey = taskKey({ name, key })
    const existing = slots?.key !== undefined ? flights.get(flightKey) : undefined
    const task =
      slots !== undefined && existing === undefined
        ? reserveTask({
            name,
            details: { command: name, input: decoded, ...(slots.key !== undefined ? { key } : {}) },
          })
        : existing
    if (task !== undefined && slots?.key !== undefined && existing === undefined)
      flights.set(flightKey, task)
    return enqueue(async () => {
      if (disposed === true) throw new ControlError('Disposed', 'App is disposed')
      const before = definition.state.get()
      commandActive = true
      dirty = false
      executingCommand = name
      let value: unknown
      try {
        value =
          slots !== undefined
            ? existing !== undefined
              ? undefined
              : await slots.apply?.(context, decoded)
            : await ('run' in command ? command.run(context, decoded) : undefined)
        value =
          task !== undefined
            ? { id: task.id, name: task.name }
            : await parse(command.output ?? Null, value === undefined ? null : value)
      } catch (error) {
        const structured = asyncError(error, command.errors)
        try {
          if (task !== undefined && existing === undefined) {
            task.error = structured
            task.status = 'failed'
          }
          throw error instanceof ControlError
            ? error
            : new ControlError('CommandFailed', structured.message, -32000, structured)
        } finally {
          if (task !== undefined && existing === undefined && flights.get(flightKey) === task)
            flights.delete(flightKey)
          if (task !== undefined && existing === undefined) retainSettled(task)
          commandActive = false
          executingCommand = undefined
          if (dirty !== false || task !== undefined) refresh(true)
        }
      }
      if (task !== undefined && existing === undefined && slots !== undefined) {
        runTask({
          task,
          work: async () => {
            try {
              return await slots.task(context, decoded, before)
            } catch (error) {
              const structured = asyncError(error, command.errors)
              if (slots.rollback !== undefined)
                await enqueue(async () => {
                  commandActive = true
                  dirty = false
                  try {
                    await slots.rollback!(context, decoded, before, structured)
                  } finally {
                    commandActive = false
                    if (disposed === false) refresh(true)
                  }
                })
              task.error = structured
              throw structured
            }
          },
          errors: command.errors,
        })
      }
      commandActive = false
      executingCommand = undefined
      refresh(true)
      const result = { result: value, ...snapshot(returnQueries) }
      if (task !== undefined && existing === undefined) task.receipt = result
      return result
    })
  }
  const idle = async (returnQueries: readonly QuerySelection[] = []) => {
    snapshot(returnQueries)
    while (true) {
      const queued = tail
      // eslint-disable-next-line no-await-in-loop -- Drain serialized commands before awaiting the tasks they can start.
      await queued
      // eslint-disable-next-line no-await-in-loop -- Repeat until neither command nor task completion adds more work.
      await Promise.all(pending)
      if (queued === tail && pending.size === 0) break
    }
    return { ...snapshot(returnQueries), tasks: [...tasks.values()] }
  }
  class AppControl extends Control {
    // eslint-disable-next-line overeng/named-args -- Overrides the shared positional Control.call transport contract.
    override async call(method: string, params: unknown = {}): Promise<unknown> {
      if (method === 'app.invoke') {
        const options = decode(Invoke, params)
        try {
          const value = await invoke({
            name: options.name,
            input: options.input === undefined ? {} : options.input,
            returnQueries: options.returnQueries,
          })
          this.record(method, undefined, params)
          return value
        } catch (error) {
          this.record(method, error instanceof ControlError ? error.tag : 'InternalError', params)
          throw error
        }
      }
      if (method === 'app.snapshot') return snapshot(decode(SnapshotParams, params).queries)
      if (method === 'app.tasks') return { value: [...tasks.values()], revision }
      if (method === 'app.idle') {
        const options = decode(
          Schema.Struct({
            returnQueries: Schema.optional(Schema.Array(Selection)),
            timeoutMs: Schema.optional(Schema.Finite),
          }),
          params,
        )
        const ms = options.timeoutMs ?? 5000
        if (Number.isFinite(ms) === false || ms < 0 || ms > 300000)
          throw new ControlError('InvalidInput', 'Invalid timeoutMs', -32602)
        const deferred = Promise.withResolvers<unknown>()
        const timer = setTimeout(
          () => deferred.reject(new ControlError('NotIdle', 'Idle deadline exceeded')),
          ms,
        )
        idle(options.returnQueries)
          .then(deferred.resolve, deferred.reject)
          .finally(() => clearTimeout(timer))
        return deferred.promise
      }
      return super.call(method, params)
    }
  }
  const control: Control = new AppControl(
    definition.identity,
    definition.warn !== undefined ? { warn: definition.warn } : {},
  )
  for (const feature of [
    'app.idle',
    'returnQueries',
    'app.tasks',
    'app.subscribe',
    'app.snapshot',
    'v3.1',
  ])
    control.feature(feature)
  const observation = control.observe(subscribe)
  for (const [name, query] of Object.entries(definition.queries)) {
    control.query(
      name,
      {
        description: description(name, query.schema, query.description, definition.warn),
        ...(query.kind === 'async' || query.kind === 'projected'
          ? { input: query.input, errors: query.errors }
          : {}),
        output: documentSchema(envelope(query.schema.jsonSchema())),
      },
      (input) => read({ name, input }),
    )
  }
  control.query(
    'tasks',
    {
      description: 'Latest task per command and key.',
      output: documentSchema(envelope({ type: 'array', items: {} })),
    },
    () => read({ name: 'tasks' }),
  )
  for (const [name, command] of Object.entries(commands)) {
    control.action(
      name,
      {
        description: description(
          name,
          command.input ?? Empty,
          command.description,
          definition.warn,
        ),
        ...(command.input !== undefined ? { input: command.input } : {}),
        output: receipt('task' in command ? TaskRef : (command.output ?? Null)),
        ...(command.errors !== undefined ? { errors: command.errors } : {}),
        ...('task' in command && command.key !== undefined ? { key: true } : {}),
        ...(command.refetches !== undefined && command.refetches !== ''
          ? { refetches: command.refetches }
          : {}),
        effect: command.effect ?? 'write',
      },
      (input) => invoke({ name, input }),
    )
  }
  const subscribeQuery = ({
    name,
    listener,
    input = {},
  }: {
    name: string
    listener: () => void
    input?: unknown
  }) => {
    const selection = normalizeSelection({ name, input })
    const query = definition.queries[name]
    const sources =
      query?.kind === 'async'
        ? [query]
        : query?.kind === 'projected'
          ? Object.values(query.sources)
          : []
    const keys = sources.map((source) => {
      const key = sourceKey({ query: source, input: selection.input })
      const entry = active.get(key)
      if (entry !== undefined) entry.count++
      else active.set(key, { query: source, input: selection.input, count: 1 })
      sourceEntry({ query: source, input: selection.input })
      return key
    })
    const stop = subscribe(listener)
    let stopped = false
    return () => {
      if (stopped === true) return
      stopped = true
      stop()
      for (const key of keys) {
        const entry = active.get(key)
        if (entry !== undefined && --entry.count === 0) active.delete(key)
      }
    }
  }
  const readTasks = ((selection?: TaskSelection) => {
    const task =
      selection !== undefined
        ? latest.get(taskKey({ name: selection.command, key: selection.key }))
        : undefined
    return {
      value:
        selection !== undefined ? (task !== undefined ? { ...task } : undefined) : taskValues(),
      revision,
    }
  }) as TasksQuery['get']
  const tasksQuery: TasksQuery = {
    get: readTasks,
    peek: readTasks,
    subscribe,
  }
  // These mapped types live once in the core; stack libraries do not re-cast handles.
  const queries = Object.assign(
    Object.fromEntries(
      Object.keys(definition.queries).map((name) => [
        name,
        {
          get: (input?: unknown) => read({ name, input }),
          peek: (input?: unknown) => read({ name, input, activate: false }),
          // eslint-disable-next-line overeng/named-args -- Implements the public positional Query.subscribe contract.
          subscribe: (listener: () => void, input?: unknown) =>
            subscribeQuery({ name, listener, input }),
        },
      ]),
    ),
    { tasks: tasksQuery },
  ) as {
    [TKey in keyof TQueries]: TQueries[TKey] extends AsyncQuery<infer TInput, infer TValue>
      ? Query<AsyncValue<TValue>, TInput>
      : TQueries[TKey] extends ProjectedQuery<TState, infer TInput, infer TValue>
        ? Query<AsyncValue<TValue>, TInput>
        : Query<Output<TQueries[TKey]['schema']>>
  } & { tasks: TasksQuery }
  const handles = Object.fromEntries(
    Object.keys(commands).map((name) => {
      // eslint-disable-next-line overeng/named-args -- Implements the public positional Command invocation contract.
      const call = (input: unknown, options?: { returnQueries?: readonly QuerySelection[] }) =>
        invoke({ name, input, returnQueries: options?.returnQueries })
      return [
        name,
        Object.assign(call, {
          invoke: call,
          task: (key?: unknown) => tasksQuery.get({ command: name, key }),
          subscribe,
        }),
      ]
    }),
  ) as { [TKey in keyof TInputs]: Command<Output<TInputs[TKey]>> } & RefetchCommands<TQueries>
  return {
    queries,
    commands: handles,
    control,
    idle,
    snapshot,
    peekSnapshot,
    subscribe,
    refetchActive: context.refetchActive,
    // eslint-disable-next-line overeng/named-args -- Preserve the public positional watch subscription API.
    watch: (listener: (frame: Snapshot) => void, selections?: readonly QuerySelection[]) => {
      const selected =
        selections?.map(normalizeSelection) ??
        [...projections.keys()].map((name) => ({ name, input: {} }))
      const stops = selected.map(({ name, input }) =>
        subscribeQuery({ name, listener: () => {}, input }),
      )
      const stop = subscribe(() => listener(snapshot(selected)))
      listener(snapshot(selected))
      return () => {
        stop()
        for (const stopQuery of stops) stopQuery()
      }
    },
    dispose: () => {
      disposed = true
      unsubscribe()
      observation.dispose()
      listeners.clear()
      active.clear()
    },
  }
}

/** The library owns revision counting; external writers supply only a projection-visible commit hook. */
export const externalStore = <TState>(store: {
  getState(): TState
  subscribe(listener: () => void): () => void
}): StatePort<TState> => ({
  get: store.getState,
  subscribeCommits: store.subscribe,
})
/** Adapt committed reads and notifications into the app's state port. */
// eslint-disable-next-line overeng/named-args -- Preserve the public positional observable adapter API.
export const observable = <TState>(
  get: () => TState,
  subscribeCommits: CommitSource['subscribeCommits'],
): StatePort<TState> => ({ get, subscribeCommits })
