import { Schema } from 'effect'

import {
  asyncError,
  AsyncValue,
  combineErrors,
  type AsyncQuery,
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
  /** Binding adapter: publish the visible projection without committing it to the base state. */
  project?(state: TState): void
}
/** Command execution services for state access, tasks and async refetches. */
export interface Context<TState> {
  state: StatePort<TState>
  task(work: () => Promise<unknown>): TaskRef
  task(name: string, work: () => Promise<unknown>): TaskRef
  refetch<TInput, TValue>(query: AsyncQuery<TInput, TValue>, input: TInput): TaskRef
  refetchActive(): readonly TaskRef[]
}
/** Task execution identity is stable for the entire attempt and explicit retries. */
export interface TaskContext<TState> extends Context<TState> {
  readonly idempotencyKey: string
  /** Publish an authoritative write and acknowledge this task's optimistic overlay atomically. */
  commit(write: () => void): void
}
/** A pure immutable transformation rebased over committed state and earlier overlays. */
export type StatePatch<TState> = (state: TState) => NoInfer<TState>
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
  idempotencyKey?: string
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
  optimistic?(input: TInput): StatePatch<TState>
  apply?(ctx: Context<TState>, input: TInput): unknown | Promise<unknown>
  task(ctx: TaskContext<TState>, input: TInput, before: TState): unknown | Promise<unknown>
  rollback?(
    ctx: TaskContext<TState>,
    input: TInput,
    before: TState,
    error: AsyncError,
  ): unknown | Promise<unknown>
  key?(input: TInput): unknown
  errors?: OpSchema
}
type QuerySpec<TState> =
  | {
      kind?: 'sync'
      schema: OpSchema
      errors?: OpSchema
      description?: string
      select(state: TState): unknown
    }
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
const loadingValue = ({
  previous,
}: {
  previous: AsyncValue<unknown> | undefined
}): AsyncValue<unknown> =>
  previous !== undefined && 'value' in previous
    ? {
        _tag: 'Loading',
        stale: true,
        value: previous.value,
        ...('error' in previous && previous.error !== undefined ? { error: previous.error } : {}),
      }
    : { _tag: 'Loading', stale: false }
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
  errors?: OpSchema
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
  let visibleState = definition.state.get()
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
  const sourceErrors = new Map(
    [...asyncSources.keys()].map((query) => [query, query.errors ?? definition.errors]),
  )
  const queryMetadata = new Map(
    Object.values(definition.queries).map((query) => {
      const errors =
        query.errors ??
        (query.kind === 'projected'
          ? combineErrors(Object.values(query.sources).map((source) => sourceErrors.get(source)))
          : definition.errors)
      return [
        query,
        {
          errors,
          schema:
            (query.kind === 'async' || query.kind === 'projected') && errors !== query.errors
              ? AsyncValue(query.valueSchema, errors)
              : query.schema,
        },
      ] as const
    }),
  )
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
  const flights = new Map<string, { task: Task; settled: Promise<void> }>()
  const overlays = new Map<number, StatePatch<TState>>()
  type OverlayScope = {
    task: Task
    key: string | undefined
    children: Set<number> | undefined
    childFailed: boolean
  }
  const overlayGroups = new Map<string, Map<number, OverlayScope>>()
  const taskOverlays = new Map<number, OverlayScope>()
  const isHeld = (owner: OverlayScope) => taskOverlays.get(owner.task.id) === owner
  const refetchParents = new Map<number, Set<OverlayScope>>()
  let overlayRevision = 0
  let projectedOverlayRevision = -1
  let projectedBase = visibleState
  const asyncCache = new Map<
    string,
    {
      value: AsyncValue<unknown>
      published: AsyncValue<unknown>
      ref?: TaskRef
      pending: boolean
      staged?:
        | Array<{ value: AsyncValue<unknown>; owners: Set<OverlayScope> | undefined }>
        | undefined
    }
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
  const taskValues = () => {
    const values: Task[] = []
    for (const task of tasks.values())
      if (
        task.status === 'pending' ||
        latest.get(taskKey({ name: task.command ?? task.name, key: task.key })) === task
      )
        values.push({ ...task })
    return values
  }
  const projectState = () => {
    const base = definition.state.get()
    if (base !== projectedBase || overlayRevision !== projectedOverlayRevision) {
      let state = base
      for (const patch of overlays.values()) state = patch(state)
      visibleState = state
      projectedBase = base
      projectedOverlayRevision = overlayRevision
      definition.state.project?.(state)
    }
  }
  const refresh = (advance = false) => {
    const nextRevision = advance === true ? revision + 1 : revision
    projectState()
    const state = visibleState
    const frame = new Map<string, Envelope>()
    for (const [name, query] of Object.entries(definition.queries))
      if (query.kind !== 'async' && query.kind !== 'projected')
        frame.set(name, {
          value: parseSync(query.schema, query.select(state)),
          revision: nextRevision,
        })
    for (const entry of asyncCache.values()) {
      if (entry.staged !== undefined) {
        let landed: AsyncValue<unknown> | undefined
        while (entry.staged.length !== 0) {
          const next = entry.staged[0]!
          let held = false
          if (next.owners !== undefined)
            for (const owner of next.owners)
              if (isHeld(owner) === true) {
                held = true
                break
              }
          if (held === true) break
          landed = entry.staged.shift()!.value
        }
        if (entry.staged.length !== 0) {
          if (landed !== undefined) entry.published = loadingValue({ previous: landed })
          continue
        }
        entry.staged = undefined
      }
      entry.published = entry.value
    }
    revision = nextRevision
    projections = frame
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
        value: parseSync(
          queryMetadata.get(query)!.schema,
          query.project(visibleState, states, decoded),
        ),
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
    details?: Pick<Task, 'command' | 'input' | 'key' | 'idempotencyKey'>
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
  const dropOverlay = (scope: OverlayScope) => {
    taskOverlays.delete(scope.task.id)
    if (overlays.delete(scope.task.id) === true) overlayRevision++
    if (scope.key !== undefined) {
      const group = overlayGroups.get(scope.key)
      group?.delete(scope.task.id)
      if (group?.size === 0) overlayGroups.delete(scope.key)
    }
    if (scope.children !== undefined) {
      for (const id of scope.children) {
        const parents = refetchParents.get(id)
        parents?.delete(scope)
        if (parents?.size === 0) refetchParents.delete(id)
      }
      scope.children = undefined
    }
  }
  const acknowledgeOverlay = (scope: OverlayScope) => {
    if (taskOverlays.get(scope.task.id) !== scope) return
    if (scope.key === undefined) dropOverlay(scope)
    else {
      const group = overlayGroups.get(scope.key)!
      for (const predecessor of group.values())
        if (predecessor.task.id <= scope.task.id) dropOverlay(predecessor)
    }
  }
  const releaseSettledOverlays = () => {
    const ready = new Set<OverlayScope>()
    for (const scope of taskOverlays.values()) {
      if (scope.task.status === 'failed') dropOverlay(scope)
      else if (scope.task.status === 'done' && (scope.children?.size ?? 0) === 0) {
        if (scope.childFailed === true) dropOverlay(scope)
        else ready.add(scope)
      }
    }
    // Shared sources join publication cohorts. Pruning to a fixed point also handles
    // transitive overlaps: a ready owner cannot disappear before its source can publish.
    let removed: boolean
    do {
      removed = false
      for (const entry of asyncCache.values()) {
        if (entry.staged === undefined) continue
        let blocked = false
        for (const stage of entry.staged) {
          if (stage.owners === undefined) continue
          for (const owner of stage.owners)
            if (isHeld(owner) === true && ready.has(owner) === false) {
              blocked = true
              break
            }
          if (blocked === true)
            for (const owner of stage.owners) if (ready.delete(owner) === true) removed = true
        }
      }
      // A successor cannot acknowledge truth withheld by a predecessor's cohort.
      // Pending-child predecessors retain the existing same-key liveness bound.
      for (const scope of ready) {
        if (scope.key === undefined) continue
        for (const predecessor of overlayGroups.get(scope.key)!.values())
          if (
            predecessor.task.id < scope.task.id &&
            predecessor.task.status === 'done' &&
            (predecessor.children?.size ?? 0) === 0 &&
            ready.has(predecessor) === false
          ) {
            ready.delete(scope)
            removed = true
            break
          }
      }
    } while (removed === true)
    for (const scope of ready) acknowledgeOverlay(scope)
  }
  const runTask = ({
    task,
    work,
    errors,
    onSettled,
  }: {
    task: Task
    work: () => unknown | Promise<unknown>
    errors?: OpSchema | undefined
    onSettled?: (() => void) | undefined
  }) => {
    let started: Promise<unknown>
    try {
      started = Promise.resolve(work())
    } catch (error) {
      started = Promise.reject(error)
    }
    const finish = () => {
      pending.delete(completion)
      retainSettled(task)
      const key = taskKey({ name: task.command ?? task.name, key: task.key })
      if (flights.get(key)?.task === task) flights.delete(key)
      onSettled?.()
      const parents = refetchParents.get(task.id)
      if (parents !== undefined) {
        refetchParents.delete(task.id)
        for (const parent of parents) {
          parent.children?.delete(task.id)
          if (task.status === 'failed') parent.childFailed = true
        }
      }
      releaseSettledOverlays()
      if (commandActive === true) dirty = true
      else if (disposed === false) refresh(true)
    }
    // Task outcome, cache transition and publication share one synchronous settle callback.
    const completion = started.then(
      (result) => {
        task.result = result
        task.status = 'done'
        finish()
      },
      (error) => {
        if (task.error === undefined || task.error !== error) task.error = asyncError(error, errors)
        task.status = 'failed'
        finish()
      },
    )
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
      return startFetch({ query, input: parseSync(query.input, input), force: true })
    },
    refetchActive() {
      return [...active.values()].map(({ query, input }) =>
        startFetch({ query, input, force: true }),
      )
    },
  }
  const startFetch = ({
    query,
    input,
    force = false,
  }: {
    query: AsyncQuery
    input: unknown
    force?: boolean
  }): TaskRef => {
    const key = sourceKey({ query, input })
    const source = asyncSources.get(query)!
    let entry = asyncCache.get(key)
    if (entry?.pending === true && force === false) return entry.ref!
    const loading = loadingValue({ previous: entry?.value })
    const task = reserveTask({ name: `${source.name}.fetch`, details: { input, key: input } })
    const ref = { id: task.id, name: task.name }
    if (entry?.pending === true) {
      const superseded = entry.ref!
      const parents = refetchParents.get(superseded.id)
      if (parents !== undefined) {
        refetchParents.delete(superseded.id)
        refetchParents.set(task.id, parents)
        for (const parent of parents) {
          parent.children?.delete(superseded.id)
          parent.children?.add(task.id)
        }
      }
    }
    if (entry === undefined || entry.pending === true) {
      entry = {
        value: loading,
        published: entry?.published ?? loading,
        staged: entry?.staged,
        pending: true,
        ref,
      }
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
      work: async () => parse(query.valueSchema, await query.load(input)),
      onSettled: () => {
        if (asyncCache.get(key) !== current || current.ref?.id !== task.id) return
        current.value =
          task.status === 'done'
            ? { _tag: 'Success', stale: false, value: task.result }
            : 'value' in loading
              ? { _tag: 'Failure', stale: true, value: loading.value, error: task.error! }
              : { _tag: 'Failure', stale: false, error: task.error! }
        current.pending = false
        const owners = refetchParents.get(task.id)
        if (owners !== undefined || current.staged !== undefined)
          (current.staged ??= []).push({ value: current.value, owners })
      },
      errors: sourceErrors.get(query),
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
    const errors = command.errors ?? definition.errors
    const key = slots?.key?.(decoded)
    const flightKey = taskKey({ name, key })
    const flight = slots?.key !== undefined ? flights.get(flightKey) : undefined
    const previous = slots?.key !== undefined ? (flight?.task ?? latest.get(flightKey)) : undefined
    const sameIntent = previous !== undefined && canonical(previous.input) === canonical(decoded)
    const existing =
      sameIntent === true && flight?.task.status === 'pending' ? flight.task : undefined
    const task =
      slots !== undefined && existing === undefined
        ? reserveTask({
            name,
            details: {
              command: name,
              input: decoded,
              idempotencyKey:
                sameIntent === true &&
                previous?.status === 'failed' &&
                previous.idempotencyKey !== undefined
                  ? previous.idempotencyKey
                  : crypto.randomUUID(),
              ...(slots.key !== undefined ? { key } : {}),
            },
          })
        : existing
    const settlement =
      task !== undefined && existing === undefined && slots?.key !== undefined
        ? Promise.withResolvers<void>()
        : undefined
    if (task !== undefined && settlement !== undefined)
      flights.set(flightKey, { task, settled: settlement.promise })
    const overlay: OverlayScope | undefined =
      task !== undefined && existing === undefined && slots?.optimistic !== undefined
        ? {
            task,
            key: slots.key !== undefined ? flightKey : undefined,
            children: undefined,
            childFailed: false,
          }
        : undefined
    if (task !== undefined && overlay !== undefined) {
      taskOverlays.set(task.id, overlay)
      if (overlay.key !== undefined) {
        let group = overlayGroups.get(overlay.key)
        if (group === undefined) {
          group = new Map()
          overlayGroups.set(overlay.key, group)
        }
        group.set(task.id, overlay)
      }
    }
    return enqueue(async () => {
      let before: TState
      commandActive = true
      dirty = false
      executingCommand = name
      let value: unknown
      try {
        if (disposed === true) throw new ControlError('Disposed', 'App is disposed')
        before = definition.state.get()
        if (task !== undefined && overlay !== undefined && slots?.optimistic !== undefined) {
          overlays.set(task.id, slots.optimistic(decoded))
          overlayRevision++
          projectState()
        }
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
        const structured = asyncError(error, errors)
        try {
          if (task !== undefined && existing === undefined) {
            task.error = structured
            task.status = 'failed'
          }
          throw error instanceof ControlError
            ? error
            : new ControlError('CommandFailed', structured.message, -32000, structured)
        } finally {
          if (task !== undefined && existing === undefined) {
            if (flights.get(flightKey)?.task === task) flights.delete(flightKey)
            if (overlay !== undefined) dropOverlay(overlay)
            retainSettled(task)
            settlement?.resolve()
          }
          commandActive = false
          executingCommand = undefined
          if (disposed === false && (dirty !== false || task !== undefined)) refresh(true)
        }
      }
      if (task !== undefined && existing === undefined && slots !== undefined) {
        let taskFailed = false
        const taskContext: TaskContext<TState> = {
          ...context,
          idempotencyKey: task.idempotencyKey!,
          commit: (write) => {
            const activeBefore = commandActive
            const overlayBefore = overlayRevision
            if (activeBefore === false) dirty = false
            commandActive = true
            try {
              write()
              if (overlay !== undefined && taskFailed === false) acknowledgeOverlay(overlay)
            } finally {
              commandActive = activeBefore
            }
            if (
              activeBefore === false &&
              disposed === false &&
              (dirty === true || overlayRevision !== overlayBefore)
            )
              refresh(true)
          },
        }
        if (overlay !== undefined) {
          const ownRefetch = (ref: TaskRef) => {
            if (taskOverlays.get(task.id) !== overlay || tasks.get(ref.id)?.status !== 'pending')
              return ref
            const children = (overlay.children ??= new Set())
            children.add(ref.id)
            let parents = refetchParents.get(ref.id)
            if (parents === undefined) {
              parents = new Set()
              refetchParents.set(ref.id, parents)
            }
            parents.add(overlay)
            return ref
          }
          // eslint-disable-next-line overeng/named-args -- Implements the public positional Context.refetch contract.
          taskContext.refetch = (query, queryInput) =>
            ownRefetch(context.refetch(query, queryInput))
          taskContext.refetchActive = () => context.refetchActive().map(ownRefetch)
        }
        runTask({
          task,
          onSettled: settlement?.resolve,
          work: async () => {
            if (flight !== undefined) await flight.settled
            try {
              if (disposed === true) throw new ControlError('Disposed', 'App is disposed')
              return await slots.task(taskContext, decoded, before)
            } catch (error) {
              taskFailed = true
              const structured = asyncError(error, errors)
              if (slots.rollback !== undefined && disposed === false)
                await enqueue(async () => {
                  commandActive = true
                  dirty = false
                  try {
                    await slots.rollback!(taskContext, decoded, before, structured)
                  } finally {
                    commandActive = false
                    if (disposed === false) refresh(true)
                  }
                })
              task.error = structured
              throw structured
            }
          },
          errors,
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
    const metadata = queryMetadata.get(query)!
    control.query(
      name,
      {
        description: description(name, query.schema, query.description, definition.warn),
        ...(query.kind === 'async' || query.kind === 'projected' ? { input: query.input } : {}),
        ...(metadata.errors !== undefined ? { errors: metadata.errors } : {}),
        output: documentSchema(envelope(metadata.schema.jsonSchema())),
      },
      (input) => read({ name, input }),
    )
  }
  control.query(
    'tasks',
    {
      description: 'Pending tasks and latest outcome per command and key.',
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
        ...((command.errors ?? definition.errors) !== undefined
          ? { errors: command.errors ?? definition.errors }
          : {}),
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
      overlays.clear()
      overlayGroups.clear()
      taskOverlays.clear()
      refetchParents.clear()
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
