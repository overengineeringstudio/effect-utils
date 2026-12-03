// Vendored portable suite: @overeng/app-control/test/conformance.ts.
// Only Bun and broker-peer imports differ; re-vendor assertions as one unit.
// Upstream commit: dafa347e0b31f53341cbb8ca718eb539076dae35.
// Upstream SHA-256: 7183dc02d47027b89b0ce29ac3c594b625cc0768b487f6d4bce8387eb37ace99
import { Schema } from 'effect'
import { expect } from 'bun:test'

import { Description } from './peer/src/client.ts'
import type { Connection } from './peer/src/client.ts'
import { ControlError, result, validateDocument } from './peer/src/protocol.ts'
import { decode } from './peer/src/protocol.ts'
/**
 * Identifies the protocol realism and benchmark-parity assertions in this suite.
 *
 * Changelog:
 * - realism-4: same-turn gate batches record every committed frame, checking multi-child
 *   publication, shared-owner cohorts and unrelated same-tick settlement with append overlays.
 * - realism-3: test-only Inbox probes (`probeState`, `probeServer`, `probeView`,
 *   `probeQueryFailure`, `probeTaskOutcome`, `probeRelease`, `probeSave`, `probeTaskFailure`) pin
 *   undeclared and undecodable task/async-query failures to exactly `{ tag: 'TaskFailed', message }`
 *   with no data; keyed changed-input serialization with queued-task visibility; same-key overlays
 *   stacked in issue order, each released atomically by its own commit or failure; idempotency-key
 *   join, failed-retry reuse and fresh keys; refetch-based overlays outliving settled commands
 *   until their own child fetch lands; and latest-wins explicit refetch where a superseded result
 *   neither publishes nor releases overlays.
 */
export const SUITE_VERSION = '3.1-realism-4+j4-p9'

type Item = { id: string; unread: boolean; archived: boolean }
type Snapshot = { value: unknown; revision: number }
type QueryValue = { name: string; input: unknown; value: unknown }
type WireTask = {
  id: number
  name: string
  status: string
  error?: unknown
  input?: unknown
  result?: unknown
}
type ProbeAttempt = { key: string; value: string; idempotencyKey: string }
type ProbeState = { values: Record<string, string[]>; attempts: ProbeAttempt[] }
type Frame = { revision: number; queries: QueryValue[] }
type Receipt = Frame & { result: unknown }
type GateRelease = { channel: 'save' | 'fetch'; key: string; call: number; ok: boolean }
const RecordedFrames = Schema.Array(
  Schema.Struct({
    revision: Schema.Int.check(Schema.isGreaterThan(-1)),
    queries: Schema.Array(
      Schema.Struct({
        name: Schema.Literals(['probeView']),
        input: Schema.Struct({ key: Schema.String }),
        value: Schema.Unknown,
      }),
    ),
  }),
)
type RecordedFrame = (typeof RecordedFrames.Type)[number]
const ObservedTag = Schema.Struct({ _tag: Schema.Literals(['Loading', 'Success']) })
const queryValue = (frame: Frame, name: string): unknown => {
  const entry = frame.queries.find((query) => query.name === name)
  expect(entry).toBeDefined()
  return entry!.value
}
/** Exercise the complete Inbox protocol contract against an isolated connection. */
export const runConformance = async (connection: Connection): Promise<void> => {
  let sequence = 0,
    revision = 0
  const rpc = async (method: string, params: unknown = {}): Promise<unknown> => {
    const id = ++sequence
    const response = await connection.request({ jsonrpc: '2.0', id, method, params })
    expect(response.id).toBe(id)
    return result(response)
  }
  const description = decode(Description, await rpc('app.describe'))
  expect(description.protocolVersion).toBe(3)
  expect(description.app).toBe('inbox')
  expect(description.build.machineVersion.length).toBeGreaterThan(0)
  expect(description.capabilities).toEqual(expect.arrayContaining(['v3.1', 'app.snapshot']))
  const requiredQueries = ['items', 'selection', 'counts', 'view', 'stars']
  const requiredCommands = [
    'open',
    'markUnread',
    'archive',
    'unarchive',
    'undo',
    'dismissToast',
    'setFolder',
    'setFilter',
    'setTheme',
    'setDensity',
    'setSettingsOpen',
    'sync',
    'refetchDetail',
    'starRemote',
  ]
  const taskCommands: Record<string, true> = { sync: true, refetchDetail: true, starRemote: true }
  for (const [kind, names] of [
    ['query', [...requiredQueries, 'itemDetail', 'detailView']],
    ['command', requiredCommands],
  ] as const)
    for (const name of names) {
      const op = description.ops.find((op) => op.name === name)
      expect(op).toBeDefined()
      expect(op!.kind).toBe(kind)
      expect(op!.effect).toBe(kind === 'query' ? 'read' : 'write')
      expect(op!.description.length).toBeGreaterThan(0)
      expect(op!.input.$schema).toBe('https://json-schema.org/draft/2020-12/schema')
      expect(op!.output.$schema).toBe('https://json-schema.org/draft/2020-12/schema')
      expect(op!.examples.length).toBeGreaterThan(0)
      for (const example of op!.examples) {
        expect(example && typeof example === 'object' && 'input' in example).toBe(true)
        if (example !== null && typeof example === 'object' && 'input' in example)
          validateDocument(op!.input, example.input)
      }
    }
  const probeOps = {
    probeState: 'query',
    probeServer: 'query',
    probeView: 'query',
    probeQueryFailure: 'query',
    probeRelease: 'command',
    probeSave: 'command',
    probeTaskFailure: 'command',
    probeTaskOutcome: 'query',
    probeSavePair: 'command',
    probeReleaseBatch: 'command',
  } as const
  for (const [name, kind] of Object.entries(probeOps))
    expect(description.ops.find((op) => op.name === name)?.kind).toBe(kind)
  expect(new Set(description.ops.map((op) => op.name)).size).toBe(description.ops.length)
  for (const name of requiredCommands) {
    const schema = description.ops.find((op) => op.name === name)!.output
    const sample = {
      result: Boolean(taskCommands[name]) === true ? { id: 1, name } : null,
      revision: 1,
      queries: [],
    }
    expect(() => validateDocument(schema, sample)).not.toThrow()
    if (Boolean(taskCommands[name]) === true) {
      for (const bad of [
        null,
        { id: '1', name },
        { id: 0, name },
        { id: 1.5, name },
        { id: 1 },
        { id: 1, name, extra: true },
      ])
        expect(() => validateDocument(schema, { ...sample, result: bad })).toThrow()
    } else expect(() => validateDocument(schema, { ...sample, result: 1 })).toThrow()
  }
  const snapshot = (value: unknown): Snapshot => {
    const envelope = value as Snapshot
    expect(Number.isSafeInteger(envelope.revision)).toBe(true)
    expect(envelope.revision).toBeGreaterThanOrEqual(revision)
    revision = envelope.revision
    return envelope
  }
  const query = async (name: string) => {
    const value = await rpc('app.query', { name, input: {} })
    validateDocument(description.ops.find((op) => op.name === name)!.output, value)
    return snapshot(value).value as Record<string, unknown> & Item[]
  }
  const invoke = async (name: string, input: unknown = {}) => {
    const before = revision
    const value = (await rpc('app.invoke', {
      name,
      input,
      returnQueries: requiredQueries,
    })) as Receipt
    validateDocument(description.ops.find((op) => op.name === name)!.output, value)
    expect(value.revision).toBe(before + 1)
    if (Boolean(taskCommands[name]) === false) expect(value.result).toBeNull()
    snapshot(value)
    for (const entry of value.queries) {
      expect(entry.input).toEqual({})
      expect(await query(entry.name)).toEqual(entry.value)
    }
    expect(value.queries.map((entry) => entry.name).sort()).toEqual([...requiredQueries].sort())
    const frame = (await rpc('app.snapshot', { queries: requiredQueries })) as Frame
    expect(frame.revision).toBe(value.revision)
    expect(frame.queries).toEqual(value.queries)
    return value
  }
  const tagged = async (method: string, params: unknown, tag: string) => {
    try {
      await rpc(method, params)
      throw new Error(`Expected ${tag}`)
    } catch (error) {
      expect(error).toBeInstanceOf(ControlError)
      expect((error as ControlError).tag).toBe(tag)
    }
  }
  expect((await query('items')).length).toBe(12)
  expect(await query('selection')).toBeNull()
  expect(await query('counts')).toEqual({
    total: 12,
    unreadByFolder: { work: 4, personal: 3 },
    filters: { all: 12, unread: 7, archived: 0 },
  })
  await tagged('app.query', { name: 'no-such-op', input: {} }, 'UnknownOp')
  await tagged('app.invoke', { name: 'setTheme', input: { theme: 'blue' } }, 'InvalidInput')
  await tagged('app.invoke', { name: 'undo', input: null }, 'InvalidInput')
  await tagged(
    'app.invoke',
    { name: 'setTheme', input: { theme: 'dark' }, returnQueries: ['missing'] },
    'UnknownOp',
  )
  expect((await query('view')).theme).toBe('light')
  await tagged('no.such.method', {}, 'MethodNotFound')
  await tagged(
    'app.wait',
    { query: 'view', predicate: { pointer: '/theme', op: 'equals', value: 'blue' }, timeoutMs: 20 },
    'Timeout',
  )
  const beforeFolder = revision
  const selectedFolder = await invoke('setFolder', { folder: 'work' })
  expect(selectedFolder.revision).toBeGreaterThan(beforeFolder)
  expect((await query('items')).length).toBe(6)
  await invoke('setFolder', { folder: 'personal' })
  expect((await query('items')).length).toBe(6)
  await invoke('setFolder', { folder: 'all' })
  await invoke('setFilter', { filter: 'unread' })
  expect((await query('items')).length).toBe(7)
  await invoke('setFilter', { filter: 'all' })
  await invoke('setSettingsOpen', { open: true })
  expect((await query('view')).settingsOpen).toBe(true)
  await invoke('setTheme', { theme: 'dark' })
  expect((await query('view')).theme).toBe('dark')
  await invoke('setDensity', { density: 'compact' })
  expect((await query('view')).density).toBe('compact')
  await invoke('setTheme', { theme: 'light' })
  await invoke('setDensity', { density: 'comfortable' })
  await invoke('setSettingsOpen', { open: false })
  // Bug 1: the detail path preserves a stale badge, unlike the list path.
  await invoke('open', { id: 'work-01' })
  expect((await query('selection')).unread).toBe(false)
  expect((await query('counts')).unreadByFolder).toEqual({ work: 3, personal: 3 })
  await invoke('markUnread', { id: 'work-01' })
  await invoke('archive', { id: 'work-01', from: 'detail' })
  expect((await query('selection')).archived).toBe(true)
  expect((await query('counts')).unreadByFolder).toEqual({ work: 4, personal: 3 })
  expect((await query('counts')).filters).toEqual({ all: 11, unread: 6, archived: 1 })
  expect((await query('items')).some((item) => item.id === 'work-01')).toBe(false)
  await invoke('unarchive', { id: 'work-01' })
  await invoke('dismissToast')
  expect((await query('view')).toast).toBeNull()
  // Bug 2: undo restores the oldest archive despite a latest-item toast.
  await invoke('archive', { id: 'work-01', from: 'list' })
  expect((await query('counts')).unreadByFolder).toEqual({ work: 3, personal: 3 })
  await invoke('archive', { id: 'work-02', from: 'list' })
  expect((await query('view')).toast).toContain('Review proposal')
  await invoke('undo')
  expect((await query('items')).some((item) => item.id === 'work-01')).toBe(true)
  expect((await query('items')).some((item) => item.id === 'work-02')).toBe(false)
  await invoke('setFilter', { filter: 'archived' })
  expect((await query('items')).map((item) => item.id)).toEqual(['work-02'])
  await invoke('unarchive', { id: 'work-02' })
  await invoke('dismissToast')
  await invoke('setFilter', { filter: 'unread' })
  // Bug 3: sync publishes live rows and folder badges but leaves tab count stale.
  const started = Date.now()
  const sync = await invoke('sync')
  expect(sync.result).toMatchObject({ name: 'sync' })
  expect((await query('view')).syncStatus).toBe('syncing')
  expect(((await rpc('app.tasks')) as Snapshot).value).toContainEqual(
    expect.objectContaining({ name: 'sync', status: 'pending' }),
  )
  await tagged('app.idle', { timeoutMs: 1 }, 'NotIdle')
  const waited = await rpc('app.wait', {
    query: 'view',
    input: {},
    predicate: { pointer: '/syncStatus', op: 'equals', value: 'idle' },
    timeoutMs: 5000,
  })
  snapshot(waited)
  const idle = (await rpc('app.idle', {
    timeoutMs: 5000,
    returnQueries: ['counts', 'view'],
  })) as Receipt & { tasks: { status: string }[] }
  snapshot(idle)
  expect(idle.tasks.every((task) => task.status === 'done')).toBe(true)
  expect(Date.now() - started).toBeGreaterThanOrEqual(800)
  expect((await query('items')).length).toBe(10)
  expect(await query('counts')).toEqual({
    total: 17,
    unreadByFolder: { work: 6, personal: 4 },
    filters: { all: 17, unread: 7, archived: 0 },
  })
  expect(queryValue(idle, 'counts')).toEqual(await query('counts'))
  await invoke('setFilter', { filter: 'all' })
  await invoke('setFilter', { filter: 'unread' })
  expect((await query('counts')).filters).toEqual({ all: 17, unread: 10, archived: 0 })
  const logs = (await rpc('app.logs')) as { method: string; name?: string }[]
  expect(logs.some((entry) => entry.method === 'app.invoke' && entry.name === 'setFilter')).toBe(
    true,
  )
  // Server-backed async query and optimistic command realism.
  const detail = async (id: string, name = 'itemDetail', expectedRevision?: number) => {
    const response = await rpc('app.query', { name, input: { id } })
    validateDocument(description.ops.find((op) => op.name === name)!.output, response)
    const envelope = snapshot(response)
    if (expectedRevision !== undefined) expect(envelope.revision).toBe(expectedRevision)
    return envelope.value
  }
  expect(await detail('work-01', 'detailView')).toEqual({ _tag: 'Loading', stale: false })
  expect(await detail('work-01')).toEqual({ _tag: 'Loading', stale: false })
  expect(((await rpc('app.tasks')) as Snapshot).value).toContainEqual(
    expect.objectContaining({ name: 'itemDetail.fetch', status: 'pending' }),
  )
  const fetchTasks = (await rpc('app.tasks')) as { value: { status: string }[] }
  expect(fetchTasks.value.filter((task) => task.status === 'pending')).toHaveLength(1)
  const fetched = (await rpc('app.idle', { timeoutMs: 5000 })) as Receipt
  snapshot(fetched)
  const oldDetail = { id: 'work-01', body: 'Server detail for work-01.', starred: false }
  expect(await detail('work-01')).toEqual({ _tag: 'Success', stale: false, value: oldDetail })
  expect(await detail('work-01', 'detailView')).toEqual({
    _tag: 'Success',
    stale: false,
    value: oldDetail,
  })
  const optimistic = await invoke('starRemote', { id: 'work-01', starred: true })
  expect(queryValue(optimistic, 'stars')).toMatchObject({ 'work-01': true })
  expect(await detail('work-01', 'detailView', optimistic.revision)).toEqual({
    _tag: 'Success',
    stale: false,
    value: { ...oldDetail, starred: true },
  })
  expect(await detail('work-01')).toEqual({ _tag: 'Success', stale: false, value: oldDetail })
  snapshot(await rpc('app.idle', { timeoutMs: 5000 }))
  await invoke('refetchDetail', { id: 'work-01' })
  expect(await detail('work-01')).toEqual({ _tag: 'Loading', stale: true, value: oldDetail })
  expect(await detail('work-01', 'detailView')).toEqual({
    _tag: 'Loading',
    stale: true,
    value: { ...oldDetail, starred: true },
  })
  snapshot(await rpc('app.idle', { timeoutMs: 5000 }))
  expect(await detail('work-01')).toEqual({
    _tag: 'Success',
    stale: false,
    value: { ...oldDetail, starred: true },
  })
  expect(await detail('work-03', 'detailView')).toEqual({ _tag: 'Loading', stale: false })
  snapshot(await rpc('app.idle', { timeoutMs: 5000 }))
  const rejected = await invoke('starRemote', { id: 'work-03', starred: true })
  expect(queryValue(rejected, 'stars')).toMatchObject({ 'work-03': true })
  expect(await detail('work-03', 'detailView', rejected.revision)).toEqual({
    _tag: 'Success',
    stale: false,
    value: { id: 'work-03', body: 'Server detail for work-03.', starred: true },
  })
  const rolledBack = (await rpc('app.idle', {
    timeoutMs: 5000,
    returnQueries: ['stars'],
  })) as Receipt & { tasks: unknown[] }
  snapshot(rolledBack)
  expect(queryValue(rolledBack, 'stars')).toMatchObject({ 'work-01': true, 'work-03': false })
  expect(rolledBack.tasks).toContainEqual(
    expect.objectContaining({
      name: 'starRemote',
      status: 'failed',
      error: {
        tag: 'RemoteRejected',
        message: 'Star rejected for work-03',
        data: { _tag: 'RemoteRejected', message: 'Star rejected for work-03', id: 'work-03' },
      },
    }),
  )
  expect(((await rpc('app.tasks')) as Snapshot).value).toEqual(rolledBack.tasks)
  expect(await detail('work-03', 'detailView', rolledBack.revision)).toEqual({
    _tag: 'Success',
    stale: false,
    value: { id: 'work-03', body: 'Server detail for work-03.', starred: false },
  })
  expect(await detail('missing')).toEqual({ _tag: 'Loading', stale: false })
  snapshot(await rpc('app.idle', { timeoutMs: 5000 }))
  const missingError = {
    tag: 'ItemNotFound',
    message: 'No detail for missing',
    data: { _tag: 'ItemNotFound', message: 'No detail for missing', id: 'missing' },
  }
  expect(await detail('missing')).toEqual({ _tag: 'Failure', stale: false, error: missingError })
  expect(await detail('missing', 'detailView', revision)).toEqual({
    _tag: 'Failure',
    stale: false,
    error: missingError,
  })
  // realism-3 probes. Gates are released explicitly; app.wait/app.idle deadlines only bound failure.
  const output = (name: string) => description.ops.find((op) => op.name === name)!.output
  const read = async (name: string, input: unknown) => {
    const response = await rpc('app.query', { name, input })
    validateDocument(output(name), response)
    return snapshot(response).value
  }
  const fire = async (name: string, input: unknown) => {
    const value = (await rpc('app.invoke', {
      name,
      input,
      returnQueries: ['probeState'],
    })) as Receipt
    validateDocument(output(name), value)
    snapshot(value)
    return value
  }
  const settle = async () => snapshot(await rpc('app.idle', { timeoutMs: 5000 }))
  const taskList = async () => snapshot(await rpc('app.tasks')).value as WireTask[]
  const taskOf = async (receipt: Receipt) => {
    const { id } = receipt.result as { id: number }
    const task = (await taskList()).find((entry) => entry.id === id)
    expect(task).toBeDefined()
    return task!
  }
  /** Release the `call`-th (1-based, start order) gated call on one channel and key. */
  const release = (channel: 'save' | 'fetch', key: string, call: number, ok: boolean) =>
    fire('probeRelease', { channel, key, call, ok }).then((receipt) =>
      expect(receipt.result).toBeNull(),
    )
  const save = (key: string, value: string, refetch = false) =>
    fire('probeSave', { key, value, refetch })
  const visible = (receipt: Receipt, key: string) =>
    (queryValue(receipt, 'probeState') as ProbeState).values[key] ?? []
  const probeState = async () => (await read('probeState', {})) as ProbeState
  let attempts = 0
  /** Block until the next save attempt's task body has started and recorded its key. */
  const attempted = async () => {
    attempts++
    const observed = (await rpc('app.wait', {
      query: 'probeState',
      input: {},
      predicate: { pointer: `/attempts/${attempts - 1}`, op: 'exists' },
      timeoutMs: 5000,
    })) as Snapshot
    snapshot(observed)
    const state = observed.value as ProbeState
    expect(state.attempts).toHaveLength(attempts)
    return state
  }
  const rejectedSave = (key: string) => ({
    tag: 'RemoteRejected',
    message: `Probe save rejected for ${key}`,
    data: { _tag: 'RemoteRejected', message: `Probe save rejected for ${key}`, id: key },
  })
  expect(await probeState()).toEqual({ values: {}, attempts: [] })

  // An undeclared tag, and a declared tag whose raw data does not decode, both normalize to
  // exactly { tag: 'TaskFailed', message }: no `data` key survives on any wire surface.
  const taskFailed = (error: unknown, message: string) => {
    expect(error).toStrictEqual({ tag: 'TaskFailed', message })
    expect(Object.keys(error as object).sort()).toEqual(['message', 'tag'])
  }
  for (const [mode, message] of [
    ['undeclared', 'Probe undeclared failure'],
    ['invalid-data', 'Probe invalid data'],
  ] as const) {
    const failing = await fire('probeTaskFailure', { mode })
    expect(failing.result).toMatchObject({ name: 'probeTaskFailure' })
    await read('probeQueryFailure', { mode })
    await settle()
    const failedTask = await taskOf(failing)
    expect(failedTask).toMatchObject({ name: 'probeTaskFailure', status: 'failed' })
    taskFailed(failedTask.error, message)
    const failedQuery = (await read('probeQueryFailure', { mode })) as { error: unknown }
    expect(failedQuery).toStrictEqual({
      _tag: 'Failure',
      stale: false,
      error: { tag: 'TaskFailed', message },
    })
    taskFailed(failedQuery.error, message)
    const fetches = (await taskList()).filter(
      (task) =>
        task.name === 'probeQueryFailure.fetch' &&
        (task.error as { message?: unknown } | undefined)?.message === message,
    )
    expect(fetches.length).toBeGreaterThan(0)
    for (const fetchTask of fetches) {
      expect(fetchTask.status).toBe('failed')
      taskFailed(fetchTask.error, message)
    }
  }

  const idOf = (receipt: Receipt) => (receipt.result as { id: number }).id
  /** Block until a task id is terminal, through the test-only probeTaskOutcome query. */
  const terminal = async (taskId: number) => {
    const frame = (await rpc('app.wait', {
      query: 'probeTaskOutcome',
      input: { taskId },
      predicate: { pointer: '/_tag', op: 'equals', value: 'Success' },
      timeoutMs: 5000,
    })) as Snapshot
    snapshot(frame)
    return (frame.value as { value: { status: 'done' | 'failed' } }).value.status
  }
  const pendingFetches = async () =>
    (await taskList())
      .filter((task) => task.name === 'probeServer.fetch' && task.status === 'pending')
      .map((task) => task.id)

  const pendingFetch = async (key: string) => {
    const fetch = (await taskList()).findLast(
      (task) =>
        task.name === 'probeServer.fetch' &&
        task.status === 'pending' &&
        task.input !== null &&
        typeof task.input === 'object' &&
        'key' in task.input &&
        task.input.key === key,
    )
    expect(fetch).toBeDefined()
    return fetch!.id
  }
  const batch = async ({
    releases,
    taskIds,
    keys,
  }: {
    releases: GateRelease[]
    taskIds: number[]
    keys: string[]
  }) => {
    const issued = await fire('probeReleaseBatch', { releases, taskIds, keys })
    expect(await terminal(idOf(issued))).toBe('done')
    const outcome = await taskOf(issued)
    expect(outcome.status).toBe('done')
    const frames = decode(RecordedFrames, outcome.result)
    expect(frames.length).toBeGreaterThan(0)
    let previous = -1
    for (const frame of frames) {
      expect(frame.revision).toBeGreaterThanOrEqual(previous)
      expect(frame.revision).toBeLessThanOrEqual(revision)
      previous = frame.revision
      expect(frame.queries.map((entry) => entry.input.key)).toEqual(keys)
      for (const entry of frame.queries)
        validateDocument(output('probeView'), { revision: frame.revision, value: entry.value })
    }
    return frames
  }
  // Same-key overlays stack in issue order; a successful commit releases exactly its own overlay
  // in the commit's revision, and the successor's network work waits for its predecessor task.
  const okFirst = await save('stack-ok', 'a')
  expect(visible(okFirst, 'stack-ok')).toEqual(['a'])
  const okSecond = await save('stack-ok', 'b')
  expect(okSecond.result).not.toEqual(okFirst.result)
  expect(visible(okSecond, 'stack-ok')).toEqual(['a', 'b'])
  expect((await attempted()).attempts.at(-1)).toMatchObject({ key: 'stack-ok', value: 'a' })
  expect(await taskOf(okFirst)).toMatchObject({ name: 'probeSave', status: 'pending' })
  expect(await taskOf(okSecond)).toMatchObject({ name: 'probeSave', status: 'pending' })
  expect((await probeState()).attempts).toHaveLength(attempts)
  await release('save', 'stack-ok', 1, true)
  const afterOk = await attempted()
  expect(afterOk.attempts.at(-1)).toMatchObject({ key: 'stack-ok', value: 'b' })
  expect(afterOk.values['stack-ok']).toEqual(['a', 'b'])
  expect(await terminal(idOf(okFirst))).toBe('done')
  expect(await taskOf(okSecond)).toMatchObject({ status: 'pending' })
  await release('save', 'stack-ok', 2, false)
  await settle()
  expect((await probeState()).values['stack-ok']).toEqual(['a'])
  expect((await taskOf(okSecond)).error).toEqual(rejectedSave('stack-ok'))

  // A failure removes only its own overlay; other keys keep theirs independently.
  const failFirst = await save('stack-fail', 'x')
  const failSecond = await save('stack-fail', 'y')
  expect(visible(failSecond, 'stack-fail')).toEqual(['x', 'y'])
  expect((await attempted()).attempts.at(-1)).toMatchObject({ key: 'stack-fail', value: 'x' })
  const other = await save('stack-other', 'z')
  expect(visible(other, 'stack-fail')).toEqual(['x', 'y'])
  expect(visible(other, 'stack-other')).toEqual(['z'])
  expect((await attempted()).attempts.at(-1)).toMatchObject({ key: 'stack-other', value: 'z' })
  await release('save', 'stack-fail', 1, false)
  const afterFail = await attempted()
  expect(afterFail.attempts.at(-1)).toMatchObject({ key: 'stack-fail', value: 'y' })
  expect(afterFail.values['stack-fail']).toEqual(['y'])
  expect(afterFail.values['stack-other']).toEqual(['z'])
  expect(await terminal(idOf(failFirst))).toBe('failed')
  expect(await taskOf(failFirst)).toMatchObject({ error: rejectedSave('stack-fail') })
  expect(await taskOf(failSecond)).toMatchObject({ status: 'pending' })
  await release('save', 'stack-fail', 2, true)
  await release('save', 'stack-other', 1, true)
  await settle()
  expect((await probeState()).values['stack-fail']).toEqual(['y'])
  expect((await probeState()).values['stack-other']).toEqual(['z'])
  expect(await taskOf(failSecond)).toMatchObject({ status: 'done' })
  expect(await taskOf(other)).toMatchObject({ status: 'done' })

  // Idempotency keys: identical pending joins, failed identical retries reuse, others are fresh.
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
  const lastKey = async () => (await probeState()).attempts.at(-1)!.idempotencyKey
  const p1 = await save('uuid', 'p')
  const failedKey = (await attempted()).attempts.at(-1)!.idempotencyKey
  expect(failedKey).toMatch(uuid)
  const joined = await save('uuid', 'p')
  expect(joined.result).toEqual(p1.result)
  expect(visible(joined, 'uuid')).toEqual(['p'])
  await release('save', 'uuid', 1, false)
  await settle()
  expect((await probeState()).attempts).toHaveLength(attempts)
  expect((await probeState()).values['uuid'] ?? []).toEqual([])
  await release('save', 'uuid', 2, false)
  const p2 = await save('uuid', 'p')
  expect(p2.result).not.toEqual(p1.result)
  await attempted()
  await settle()
  expect(await taskOf(p2)).toMatchObject({ status: 'failed', error: rejectedSave('uuid') })
  expect(await lastKey()).toBe(failedKey)
  await release('save', 'uuid', 3, true)
  await save('uuid', 'q')
  await attempted()
  await settle()
  const changedKey = await lastKey()
  expect(changedKey).toMatch(uuid)
  expect(changedKey).not.toBe(failedKey)
  await release('save', 'uuid', 4, true)
  await save('uuid', 'q')
  await attempted()
  await settle()
  const repeatedKey = await lastKey()
  expect(repeatedKey).toMatch(uuid)
  expect([failedKey, changedKey]).not.toContain(repeatedKey)
  expect((await probeState()).values['uuid']).toEqual(['q', 'q'])

  const view = async (key: string) => read('probeView', { key })
  const viewOf = (key: string, tag: 'Success' | 'Loading', values: string[]) => ({
    _tag: tag,
    stale: tag === 'Loading',
    value: { key, values },
  })
  /** The first Success frame after the gated fetch lands, captured by app.wait. */
  const landed = async (key: string) => {
    const frame = (await rpc('app.wait', {
      query: 'probeView',
      input: { key },
      predicate: { pointer: '/_tag', op: 'equals', value: 'Success' },
      timeoutMs: 5000,
    })) as Snapshot
    snapshot(frame)
    return frame.value
  }
  const primeView = async (key: string) => {
    expect(await view(key)).toEqual({ _tag: 'Loading', stale: false })
    await release('fetch', key, 1, true)
    await settle()
    expect(await view(key)).toEqual(viewOf(key, 'Success', []))
  }

  // A refetching save's overlay outlives its settled command until its own child fetch lands;
  // the old cache never shows alone and the landing frame never double-applies the overlay.
  await primeView('deferred')
  const deferred = await save('deferred', 'd', true)
  const successor = await save('deferred', 'e', true)
  expect(visible(successor, 'deferred')).toEqual(['d', 'e'])
  expect(await view('deferred')).toEqual(viewOf('deferred', 'Success', ['d', 'e']))
  await attempted()
  await release('save', 'deferred', 1, true)
  expect((await attempted()).attempts.at(-1)).toMatchObject({ key: 'deferred', value: 'e' })
  expect(await terminal(idOf(deferred))).toBe('done')
  expect(await pendingFetches()).toHaveLength(1)
  expect(await view('deferred')).toEqual(viewOf('deferred', 'Loading', ['d', 'e']))
  await release('fetch', 'deferred', 2, true)
  expect(await landed('deferred')).toEqual(viewOf('deferred', 'Success', ['d', 'e']))
  await release('save', 'deferred', 2, true)
  await release('fetch', 'deferred', 3, true)
  await settle()
  expect(await taskOf(successor)).toMatchObject({ status: 'done' })
  expect(await view('deferred')).toEqual(viewOf('deferred', 'Success', ['d', 'e']))
  expect((await probeState()).values['deferred'] ?? []).toEqual([])

  // Explicit refetch is latest-wins: the superseded fetch's result neither publishes nor releases
  // overlays; the latest fresh result releases both same-key overlays in one frame.
  await primeView('supersede')
  const superseded = await save('supersede', 'm', true)
  const latest = await save('supersede', 'n', true)
  expect(visible(latest, 'supersede')).toEqual(['m', 'n'])
  await attempted()
  await release('save', 'supersede', 1, true)
  expect((await attempted()).attempts.at(-1)).toMatchObject({ key: 'supersede', value: 'n' })
  expect(await terminal(idOf(superseded))).toBe('done')
  const [firstFetch] = await pendingFetches()
  expect(await pendingFetches()).toEqual([firstFetch])
  expect(await view('supersede')).toEqual(viewOf('supersede', 'Loading', ['m', 'n']))
  await release('save', 'supersede', 2, true)
  expect(await terminal(idOf(latest))).toBe('done')
  const latestFetch = (await pendingFetches()).find((id) => id !== firstFetch)
  expect(latestFetch).toBeDefined()
  expect(await view('supersede')).toEqual(viewOf('supersede', 'Loading', ['m', 'n']))
  // Fetch call 2 started before 'n' was saved, so it returns the stale record ['m'].
  await release('fetch', 'supersede', 2, true)
  await terminal(firstFetch!)
  expect(await view('supersede')).toEqual(viewOf('supersede', 'Loading', ['m', 'n']))
  expect((await probeState()).values['supersede']).toEqual(['m', 'n'])
  await release('fetch', 'supersede', 3, true)
  expect(await landed('supersede')).toEqual(viewOf('supersede', 'Success', ['m', 'n']))
  await settle()
  expect(await view('supersede')).toEqual(viewOf('supersede', 'Success', ['m', 'n']))
  expect((await probeState()).values['supersede'] ?? []).toEqual([])
  expect((await probeState()).attempts).toHaveLength(attempts)

  const assertFrames = ({
    frames,
    keys,
    expected,
    tag,
  }: {
    frames: readonly RecordedFrame[]
    keys: readonly string[]
    expected: Readonly<Record<string, readonly string[]>>
    tag?: 'Loading' | 'Success'
  }) => {
    for (const frame of frames) {
      const actual = decode(ObservedTag, frame.queries[0]!.value)._tag
      if (tag !== undefined) expect(actual).toBe(tag)
      for (const [index, key] of keys.entries())
        expect(frame.queries[index]!.value).toEqual(viewOf(key, actual, [...expected[key]!]))
    }
  }
  const pair = (key: string, otherKey: string, value: string) =>
    fire('probeSavePair', { key, otherKey, value })
  const fetchRelease = (key: string, call: number): GateRelease => ({
    channel: 'fetch',
    key,
    call,
    ok: true,
  })

  // One resolved child stays unpublished while its sibling is pending. Appending exposes
  // fresh-cache-plus-overlay duplication, unlike the former replacement-style binding test.
  await primeView('multi-left')
  await primeView('multi-right')
  const multi = await pair('multi-left', 'multi-right', 'x')
  await attempted()
  await release('save', 'multi-left', 1, true)
  expect(await terminal(idOf(multi))).toBe('done')
  expect((await taskOf(multi)).result).toBeNull()
  const multiLeft = await pendingFetch('multi-left')
  const multiRight = await pendingFetch('multi-right')
  const multiKeys = ['multi-left', 'multi-right']
  const multiExpected = { 'multi-left': ['x'], 'multi-right': ['x'] }
  const firstChild = await batch({
    releases: [fetchRelease('multi-left', 2)],
    taskIds: [multiLeft],
    keys: multiKeys,
  })
  assertFrames({ frames: firstChild, keys: multiKeys, expected: multiExpected, tag: 'Loading' })
  expect((await taskList()).find((task) => task.id === multiRight)?.status).toBe('pending')
  const lastChild = await batch({
    releases: [fetchRelease('multi-right', 2)],
    taskIds: [multiRight],
    keys: multiKeys,
  })
  assertFrames({ frames: lastChild, keys: multiKeys, expected: multiExpected })
  expect(
    lastChild.some((frame) => decode(ObservedTag, frame.queries[0]!.value)._tag === 'Success'),
  ).toBe(true)
  await settle()
  expect((await probeState()).values['multi-left'] ?? []).toEqual([])
  expect((await probeState()).values['multi-right'] ?? []).toEqual([])

  // A shared pending source joins the owners' barriers. The ready independent owner must
  // not lose its overlay before the shared truth can publish with the older owner's sibling.
  await primeView('cohort-left')
  await primeView('cohort-right')
  const cohort = await pair('cohort-left', 'cohort-right', 'p')
  await attempted()
  await release('save', 'cohort-left', 1, true)
  expect(await terminal(idOf(cohort))).toBe('done')
  const cohortLeft = await pendingFetch('cohort-left')
  const obsoleteRight = await pendingFetch('cohort-right')
  const independent = await save('cohort-right', 'q', true)
  await attempted()
  await release('save', 'cohort-right', 1, true)
  expect(await terminal(idOf(independent))).toBe('done')
  const cohortRight = await pendingFetch('cohort-right')
  const cohortKeys = ['cohort-left', 'cohort-right']
  const cohortExpected = { 'cohort-left': ['p'], 'cohort-right': ['p', 'q'] }
  const shared = await batch({
    releases: [fetchRelease('cohort-right', 2), fetchRelease('cohort-right', 3)],
    taskIds: [obsoleteRight, cohortRight],
    keys: cohortKeys,
  })
  assertFrames({ frames: shared, keys: cohortKeys, expected: cohortExpected, tag: 'Loading' })
  expect((await probeState()).values['cohort-right']).toEqual(['p', 'q'])
  const cohortDone = await batch({
    releases: [fetchRelease('cohort-left', 2)],
    taskIds: [cohortLeft],
    keys: cohortKeys,
  })
  assertFrames({ frames: cohortDone, keys: cohortKeys, expected: cohortExpected })
  expect(
    cohortDone.some((frame) => decode(ObservedTag, frame.queries[0]!.value)._tag === 'Success'),
  ).toBe(true)
  await settle()

  // A second source settles on the same response turn. Every captured related frame must
  // show the value once, including any revision caused by that unrelated source.
  await primeView('same-tick')
  const racing = await save('same-tick', 'x', true)
  await attempted()
  await release('save', 'same-tick', 1, true)
  expect(await terminal(idOf(racing))).toBe('done')
  const related = await pendingFetch('same-tick')
  expect(await view('same-tick-unrelated')).toEqual({ _tag: 'Loading', stale: false })
  const unrelated = await pendingFetch('same-tick-unrelated')
  const sameTick = await batch({
    releases: [fetchRelease('same-tick', 2), fetchRelease('same-tick-unrelated', 1)],
    taskIds: [related, unrelated],
    keys: ['same-tick', 'same-tick-unrelated'],
  })
  for (const frame of sameTick) {
    const tag = decode(ObservedTag, frame.queries[0]!.value)._tag
    expect(frame.queries[0]!.value).toEqual(viewOf('same-tick', tag, ['x']))
  }
  await settle()
  expect(await view('same-tick')).toEqual(viewOf('same-tick', 'Success', ['x']))
  expect(await view('same-tick-unrelated')).toEqual(viewOf('same-tick-unrelated', 'Success', []))
  expect((await probeState()).attempts).toHaveLength(attempts)
}
