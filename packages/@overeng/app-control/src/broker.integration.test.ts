import {
  chmod,
  lstat,
  mkdir,
  mkdtemp,
  readdir,
  rm,
  symlink,
  unlink,
  writeFile,
} from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { test, expect, vi } from 'vitest'

import { createInbox } from '../test/reference/inbox.ts'
import { startBroker, statePath } from './broker.ts'
import { brokerConnection } from './client.ts'
import { enable } from './enable.ts'
import { ownerConfig } from './native.ts'
import { result } from './protocol.ts'
const startReference = async (connection: { port: number; token: string; instanceId: string }) =>
  enable(createInbox(), { connection: { ...connection, platform: 'node' } })
test('routing, immutable-build describe cache, streamed commit notifications, cleanup', async () => {
  const broker = await startBroker({ port: 15701, stateFile: false })
  const first = await startReference({ ...broker, instanceId: 'broker-test-a' })
  const second = await startReference({ ...broker, instanceId: 'broker-test-b' })
  const connection = await brokerConnection({ ...broker, app: 'inbox' })
  let sequence = 0
  const rpc = async (method: string, instance?: string) => {
    const selected =
      instance !== undefined ? await brokerConnection({ ...broker, instance }) : connection
    try {
      return await selected.request({ jsonrpc: '2.0', id: ++sequence, method, params: {} })
    } finally {
      if (instance !== undefined) await selected.dispose()
    }
  }
  try {
    expect(result(await rpc('broker.ls'))).toHaveLength(2)
    expect(await rpc('app.describe')).toMatchObject({
      error: { data: { tag: 'AmbiguousInstance' } },
    })
    const description = result(await rpc('app.describe', 'broker-test-a'))
    expect(result(await rpc('app.describe', 'broker-test-b'))).toEqual(description)
    expect(await rpc('app.describe', 'missing')).toMatchObject({
      error: { data: { tag: 'InstanceNotFound' } },
    })
    const socket = new WebSocket(
      'ws://127.0.0.1:' +
        broker.port +
        '/clients?token=' +
        broker.token +
        '&instance=broker-test-a',
    )
    const ready = Promise.withResolvers<void>()
    socket.addEventListener('open', () => ready.resolve(), { once: true })
    socket.addEventListener('error', () => ready.reject(new Error('client socket failed')), {
      once: true,
    })
    await ready.promise
    const subscribed = Promise.withResolvers<Record<string, unknown>>()
    const notification = Promise.withResolvers<Record<string, unknown>>()
    socket.addEventListener('message', (event) => {
      const message = JSON.parse(String(event.data))
      if (message.method === 'app.notification') notification.resolve(message)
      else subscribed.resolve(message)
    })
    socket.send(
      JSON.stringify({
        jsonrpc: '2.0',
        id: 'subscribe',
        method: 'app.subscribe',
        params: { query: 'view', input: {} },
      }),
    )
    const initial = await subscribed.promise
    expect(initial).toMatchObject({ result: { value: { theme: 'light' } } })
    const selected = await brokerConnection({ ...broker, instance: 'broker-test-a' })
    try {
      result(
        await selected.request({
          jsonrpc: '2.0',
          id: 8,
          method: 'app.invoke',
          params: { name: 'setTheme', input: { theme: 'dark' } },
        }),
      )
    } finally {
      await selected.dispose()
    }
    expect(await notification.promise).toMatchObject({
      method: 'app.notification',
      params: { instanceId: 'broker-test-a', value: { theme: 'dark' } },
    })
    const closed = Promise.withResolvers<void>()
    socket.addEventListener('close', () => closed.resolve(), { once: true })
    socket.close()
    await closed.promise
  } finally {
    await connection.dispose()
    await first.dispose()
    await second.dispose()
    await broker.dispose()
  }
}, 10000)

test.skipIf(process.getuid === undefined).each(['xdg', 'fallback'])(
  '%s default discovery requires a private directory while explicit paths remain supported',
  async (runtime) => {
    const root = await mkdtemp(join(tmpdir(), 'appctl-discovery-'))
    vi.stubEnv('TMPDIR', root)
    vi.stubEnv('XDG_RUNTIME_DIR', runtime === 'xdg' ? root : undefined)
    vi.stubEnv('APPCTL_STATE', undefined)
    try {
      const state = statePath()
      expect(state).toBe(
        join(root, runtime === 'xdg' ? 'appctl' : `appctl-${process.getuid?.()}`, 'broker.json'),
      )
      const broker = await startBroker()
      try {
        expect((await ownerConfig('inbox')).port).toBe(broker.port)
        const client = await brokerConnection()
        try {
          expect(
            result(
              await client.request({
                jsonrpc: '2.0',
                id: 1,
                method: 'broker.ls',
                params: {},
              }),
            ),
          ).toEqual([])
        } finally {
          await client.dispose()
        }
        const directory = await lstat(dirname(state))
        expect(directory.uid).toBe(process.getuid?.())
        expect(directory.mode & 0o777).toBe(0o700)
        expect((await lstat(state)).mode & 0o777).toBe(0o600)
      } finally {
        await broker.dispose()
      }

      await chmod(dirname(state), 0o755)
      await expect(startBroker()).rejects.toThrow('mode 0700')
      expect(await readdir(dirname(state))).toEqual([])
      await expect(ownerConfig('inbox')).rejects.toThrow('mode 0700')
      await expect(brokerConnection()).rejects.toThrow('mode 0700')

      const explicit = await startBroker({ stateFile: state })
      try {
        expect((await ownerConfig('inbox', { env: { APPCTL_STATE: state } })).port).toBe(
          explicit.port,
        )
      } finally {
        await explicit.dispose()
      }

      await chmod(dirname(state), 0o700)
      await writeFile(state, '{}', { mode: 0o644 })
      await chmod(state, 0o644)
      await expect(ownerConfig('inbox')).rejects.toThrow('discovery file must be private')
      await expect(brokerConnection()).rejects.toThrow('discovery file must be private')
      await unlink(state)
      await symlink(join(root, 'missing-discovery.json'), state)
      await expect(ownerConfig('inbox')).rejects.toThrow('discovery file must be private')
      await expect(brokerConnection()).rejects.toThrow('discovery file must be private')
      await unlink(state)

      await rm(dirname(state), { recursive: true })
      const target = join(root, 'symlink-target')
      await mkdir(target, { mode: 0o700 })
      await symlink(target, dirname(state))
      await expect(startBroker()).rejects.toThrow('mode 0700')
      expect(await readdir(target)).toEqual([])
      await expect(ownerConfig('inbox')).rejects.toThrow('mode 0700')
      await expect(brokerConnection()).rejects.toThrow('mode 0700')
    } finally {
      vi.unstubAllEnvs()
      await rm(root, { recursive: true, force: true })
    }
  },
)
