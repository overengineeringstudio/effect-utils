import { expect } from 'vitest'

import { Description } from '../src/client.ts'
import type { Connection } from '../src/client.ts'
import { ControlError, result, validateDocument } from '../src/protocol.ts'
import { decode } from '../src/protocol.ts'
/** Identifies the protocol realism and benchmark-parity assertions in this suite. */
export const SUITE_VERSION = '3.1-realism-2+j4-p9'

type Item = { id: string; unread: boolean; archived: boolean }
type Snapshot = { value: unknown; revision: number }
type QueryValue = { name: string; input: unknown; value: unknown }
type Frame = { revision: number; queries: QueryValue[] }
type Receipt = Frame & { result: unknown }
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
}
