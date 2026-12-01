import { test, expect } from 'vitest'

import { createInbox } from '../test/reference/inbox.ts'
import { startBroker } from './broker.ts'
import { brokerConnection } from './client.ts'
import { enable } from './enable.ts'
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
