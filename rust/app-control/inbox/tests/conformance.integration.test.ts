import { spawn } from 'node:child_process'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { setTimeout as delay } from 'node:timers/promises'
import { expect, test } from 'vitest'

const referenceRoot = process.env.APP_CONTROL_PACKAGE_ROOT
if (!referenceRoot) throw new Error('Set APP_CONTROL_PACKAGE_ROOT to the TypeScript app-control reference package')
const reference = pathToFileURL(`${referenceRoot}/`)
// The reference package is selected by the test caller and is not a Rust workspace dependency.
const { startBroker } = await import(new URL('src/broker.ts', reference).href)
const { brokerConnection } = await import(new URL('src/client.ts', reference).href)
const { result, validateDocument } = await import(new URL('src/protocol.ts', reference).href)
const { runConformance, SUITE_VERSION } = await import(new URL('test/conformance.ts', reference).href)

test('Rust Inbox passes reference conformance and P9 through the actual broker', async () => {
  const broker = await startBroker({ stateFile: false })
  const directory = await mkdtemp(join(tmpdir(), 'rust-inbox-conformance-'))
  const stateFile = join(directory, 'broker.json')
  await writeFile(stateFile, JSON.stringify({ port: broker.port, token: broker.token }), { mode: 0o600 })
  const executable = process.env.APP_CONTROL_INBOX_BIN ?? fileURLToPath(new URL('../../../target/debug/inbox', import.meta.url))
  const instance = 'rust-inbox-conformance'
  const child = spawn(executable, ['--headless'], {
    env: { ...process.env, APPCTL_STATE: stateFile, APPCTL_INSTANCE: instance },
    stdio: ['ignore', 'ignore', 'pipe'],
  })
  let diagnostics = ''
  child.stderr.setEncoding('utf8').on('data', chunk => { diagnostics += chunk })
  let startupError: Error | undefined
  child.on('error', error => { startupError = error })
  const exited = Promise.withResolvers<void>()
  child.once('exit', () => exited.resolve())
  child.once('error', () => exited.resolve())
  const connection = await brokerConnection({ ...broker, instance })
  let sequence = 0
  const rpc = async (method: string, params: unknown = {}) => result(await connection.request({ jsonrpc: '2.0', id: ++sequence, method, params }))
  try {
    const deadline = Date.now() + 10_000
    for (;;) {
      if (startupError) throw startupError
      if (child.exitCode !== null || child.signalCode !== null) throw new Error(`Inbox exited during startup: ${diagnostics}`)
      const instances = await rpc('broker.ls')
      if (Array.isArray(instances) && instances.some(entry => entry.instanceId === instance)) break
      if (Date.now() >= deadline) throw new Error(`Inbox did not register: ${diagnostics}`)
      await delay(10)
    }
    await runConformance(connection)
    console.info(`suite ${SUITE_VERSION}: ${expect.getState().assertionCalls} expects`)

    const description = await rpc('app.describe') as { ops: { name: string; errors?: Record<string, unknown> }[] }
    expect(description.ops.find(op => op.name === 'refetchDetail')).toMatchObject({ refetches: 'itemDetail' })
    const first = await rpc('app.invoke', { name: 'starRemote', input: { id: 'work-03', starred: true } }) as { result: unknown }
    const duplicate = await rpc('app.invoke', { name: 'starRemote', input: { id: 'work-03', starred: true } }) as { result: unknown }
    expect(duplicate.result).toEqual(first.result)
    expect(await rpc('app.query', { name: 'stars', input: {} })).toMatchObject({ value: { 'work-03': true } })
    const settled = await rpc('app.idle', { returnQueries: ['stars'] })
    const error = { tag: 'RemoteRejected', message: 'Star rejected for work-03', data: { _tag: 'RemoteRejected', message: 'Star rejected for work-03', id: 'work-03' } }
    expect(settled).toMatchObject({ queries: [{ name: 'stars', input: {}, value: { 'work-03': false } }], tasks: expect.arrayContaining([expect.objectContaining({ key: 'work-03', status: 'failed', error })]) })
    const queuedFirst = await rpc('app.invoke', { name: 'starRemote', input: { id: 'work-03', starred: false } }) as { result: unknown }
    const queuedSecond = await rpc('app.invoke', { name: 'starRemote', input: { id: 'work-03', starred: true } }) as { result: unknown }
    expect(queuedSecond.result).not.toEqual(queuedFirst.result)
    expect(await rpc('app.query', { name: 'stars', input: {} })).toMatchObject({ value: { 'work-03': true } })
    expect(await rpc('app.idle', { returnQueries: ['stars'] })).toMatchObject({ queries: [{ name: 'stars', input: {}, value: { 'work-03': false } }] })
    const errors = description.ops.find(op => op.name === 'itemDetail')?.errors
    expect(errors).toBeDefined()
    if (errors) validateDocument(errors, { _tag: 'ItemNotFound', message: 'No detail for missing', id: 'missing' })

    const queries = ['stars', { name: 'itemDetail', input: { id: 'work-01' } }, { name: 'itemDetail', input: { id: 'work-02' } }, { name: 'detailView', input: { id: 'work-01' } }]
    await rpc('app.snapshot', { queries })
    await rpc('app.idle', { returnQueries: queries })
    const receipt = await rpc('app.invoke', { name: 'starRemote', input: { id: 'work-01', starred: false }, returnQueries: queries }) as { revision: number; queries: unknown[] }
    expect(receipt.queries).toMatchObject([
      { name: 'stars', input: {}, value: { 'work-01': false } },
      { name: 'itemDetail', input: { id: 'work-01' }, value: { value: { starred: true } } },
      { name: 'itemDetail', input: { id: 'work-02' }, value: { value: { id: 'work-02' } } },
      { name: 'detailView', input: { id: 'work-01' }, value: { value: { starred: false } } },
    ])
    expect(await rpc('app.snapshot', { queries })).toEqual({ revision: receipt.revision, queries: receipt.queries })
    await rpc('app.idle')
    await rpc('app.invoke', { name: 'refetchDetail', input: { id: 'missing' } })
    expect(await rpc('app.query', { name: 'itemDetail', input: { id: 'missing' } })).toMatchObject({ value: { _tag: 'Loading', stale: false, error: { tag: 'ItemNotFound', data: { id: 'missing' } } } })
    await rpc('app.idle')
    console.info(`suite ${SUITE_VERSION} + Rust P9: ${expect.getState().assertionCalls} expects`)
  } finally {
    await connection.dispose()
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGINT')
    await exited.promise
    await broker.dispose()
    await rm(directory, { recursive: true, force: true })
  }
}, 30_000)
