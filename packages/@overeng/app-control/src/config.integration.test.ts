import { unlink } from 'node:fs/promises'
import { createServer, type RequestListener } from 'node:http'

import { Schema } from 'effect'
import { test, expect, vi } from 'vitest'

import { startBroker } from './broker.ts'
import { brokerConnection, createClient } from './client.ts'
import { enable as enableBrowser } from './enable.ts'
import { ownerConfig, enable as enableNative } from './native.ts'
import { Registration, decode } from './protocol.ts'
import { Control, type Disposable } from './registry.ts'
import { appctl } from './vite.ts'

test('native discovery and development-only plugin share the owner config contract', async () => {
  const stateFile = new URL('../owner-test-' + crypto.randomUUID() + '.json', import.meta.url)
    .pathname
  const broker = await startBroker({ port: 15702, stateFile })
  const previous = process.env.APPCTL_STATE
  process.env.APPCTL_STATE = stateFile
  const uiAttach = { endpoint: 'http://127.0.0.1:15719', targetId: 'launcher-target' }
  let middleware!: RequestListener
  const plugin = appctl({ uiAttach, buildId: 'build-42' })
  plugin.configureServer({
    middlewares: {
      use(_path, handler) {
        middleware = handler
      },
    },
  })
  const server = createServer((request, response) => middleware(request, response))
  const listening = Promise.withResolvers<void>()
  server.once('error', listening.reject)
  server.listen(15703, '127.0.0.1', listening.resolve)
  await listening.promise
  try {
    const config = await ownerConfig('inbox', {
      env: {
        APPCTL_STATE: stateFile,
        APPCTL_INSTANCE: 'owner-selected',
        APPCTL_UI_ATTACH: JSON.stringify(uiAttach),
      },
    })
    expect(config).toMatchObject({
      port: 15702,
      token: broker.token,
      instanceId: 'owner-selected',
      uiAttach,
    })
    expect((await ownerConfig('inbox', { env: { APPCTL_STATE: stateFile } })).instanceId).toBe(
      'inbox-' + process.pid,
    )
    expect(plugin.apply).toBe('serve')
    const script = plugin.transformIndexHtml()[0]!.children
    expect(script).toContain('__APPCTL_DEV__=true')
    expect(script).not.toContain(broker.token)
    const response = await fetch('http://127.0.0.1:15703/@appctl/owner.json?app=inbox')
    expect(response.headers.get('cache-control')).toBe('no-store')
    expect(await response.json()).toMatchObject({
      port: 15702,
      instanceId: 'inbox-' + process.pid,
      platform: 'web',
      uiAttach,
    })
    const disabled = {
      control: new Control({ app: 'disabled' }),
      dispose() {
        throw new Error('disabled resource must not be acquired')
      },
    }
    expect(await enableNative(disabled, { development: false })).toBeUndefined()
    expect(await enableBrowser(disabled)).toHaveProperty('dispose')
    const client = createClient(await brokerConnection({ port: 15702, token: broker.token }))
    const lifetimes: Disposable[] = []
    const firstPage = new EventTarget()
    const secondPage = new EventTarget()
    vi.stubGlobal('__APPCTL_DEV__', true)
    vi.stubGlobal('location', new URL('http://127.0.0.1:15703/'))
    const instances = async () => decode(Schema.Array(Registration), await client.call('broker.ls'))
    const app = () => ({ control: new Control({ app: 'inbox' }), dispose() {} })
    try {
      vi.stubGlobal('window', firstPage)
      const first = await enableBrowser(app())
      lifetimes.push(first)
      const [firstInstance] = await instances()
      expect(firstInstance).toBeDefined()
      vi.stubGlobal('window', secondPage)
      lifetimes.push(await enableBrowser(app()))
      const both = await instances()
      expect(both).toHaveLength(2)
      expect(new Set(both.map((instance) => instance.instanceId)).size).toBe(2)
      expect(both).toEqual(
        expect.arrayContaining([
          expect.objectContaining({ instanceId: firstInstance!.instanceId }),
        ]),
      )
      await first.dispose()
      vi.stubGlobal('window', firstPage)
      lifetimes.push(await enableBrowser(app()))
      expect(await instances()).toEqual(
        expect.arrayContaining([
          expect.objectContaining({ instanceId: firstInstance!.instanceId }),
        ]),
      )
      lifetimes.push(
        await enableBrowser(
          { control: new Control({ app: 'explicit' }), dispose() {} },
          {
            connection: { port: 15702, token: broker.token, instanceId: 'chosen', platform: 'web' },
          },
        ),
      )
      expect(await instances()).toEqual(
        expect.arrayContaining([
          expect.objectContaining({ app: 'explicit', instanceId: 'chosen' }),
        ]),
      )
    } finally {
      vi.unstubAllGlobals()
      for (const lifetime of lifetimes) {
        // eslint-disable-next-line no-await-in-loop -- Release all page lifetimes before the broker.
        await lifetime.dispose()
      }
      await client.dispose()
    }
  } finally {
    if (previous === undefined) delete process.env.APPCTL_STATE
    else process.env.APPCTL_STATE = previous
    const closed = Promise.withResolvers<void>()
    server.close(() => closed.resolve())
    server.closeAllConnections()
    await closed.promise
    await broker.dispose()
    await unlink(stateFile).catch((error) => {
      if (error.code !== 'ENOENT') throw error
    })
  }
}, 10000)

test.each(['fetch', 'http', 'json', 'config'] as const)(
  'browser enable cleans owned resources after %s discovery failure',
  async (failure) => {
    const disposed: string[] = []
    const original = new Error('discovery failed')
    vi.stubGlobal('__APPCTL_DEV__', true)
    vi.stubGlobal('location', new URL('http://127.0.0.1/'))
    vi.stubGlobal('fetch', async () => {
      if (failure === 'fetch') throw original
      if (failure === 'http') return new Response('', { status: 503 })
      if (failure === 'json') return new Response('{')
      return Response.json({ port: 'invalid' })
    })
    try {
      const result = enableBrowser(
        {
          control: new Control({ app: 'failed' }),
          dispose: () => {
            disposed.push('app')
          },
        },
        {
          resources: [
            {
              dispose: async () => {
                disposed.push('first')
              },
            },
            {
              dispose: () => {
                disposed.push('second')
              },
            },
          ],
        },
      )
      if (failure === 'fetch') await expect(result).rejects.toBe(original)
      else await expect(result).rejects.toBeDefined()
      expect(disposed).toEqual(['first', 'second', 'app'])
    } finally {
      vi.unstubAllGlobals()
    }
  },
)

test('browser enable preserves registration failure when every owned disposer throws', async () => {
  const broker = await startBroker({ stateFile: false })
  const disposed: string[] = []
  const resourceError = new Error('resource cleanup failed')
  const appError = new Error('app cleanup failed')
  try {
    await expect(
      enableBrowser(
        {
          control: new Control({ app: 'failed' }),
          dispose() {
            disposed.push('app')
            throw appError
          },
        },
        {
          connection: { port: broker.port, token: 'wrong', instanceId: 'failed', platform: 'web' },
          resources: [
            {
              dispose() {
                disposed.push('first')
                throw resourceError
              },
            },
            {
              async dispose() {
                disposed.push('second')
                throw resourceError
              },
            },
          ],
        },
      ),
    ).rejects.toMatchObject({
      cause: expect.objectContaining({ tag: 'Unauthorized' }),
      errors: [
        expect.objectContaining({ tag: 'Unauthorized' }),
        expect.objectContaining({ errors: [resourceError, resourceError, appError] }),
      ],
    })
    expect(disposed).toEqual(['first', 'second', 'app'])
  } finally {
    await broker.dispose()
  }
})

test('browser enable cleans up after a connection cannot be established', async () => {
  const broker = await startBroker({ stateFile: false })
  await broker.dispose()
  const dispose = vi.fn()
  const appDispose = vi.fn()
  await expect(
    enableBrowser(
      { control: new Control({ app: 'failed' }), dispose: appDispose },
      {
        connection: {
          port: broker.port,
          token: broker.token,
          instanceId: 'failed',
          platform: 'web',
        },
        resources: [{ dispose }],
      },
    ),
  ).rejects.toBeDefined()
  expect(dispose).toHaveBeenCalledOnce()
  expect(appDispose).toHaveBeenCalledOnce()
})

test('browser disposal attempts transport, resources, and app even when earlier cleanup throws', async () => {
  const broker = await startBroker({ stateFile: false })
  const disposed: string[] = []
  const transportError = new Error('transport cleanup failed')
  const resourceError = new Error('resource cleanup failed')
  const control = new Control({ app: 'cleanup' })
  vi.spyOn(control, 'expose').mockImplementation(async (transport) => {
    const acquired = await transport.expose(control)
    return {
      async dispose() {
        disposed.push('transport')
        await acquired.dispose()
        throw transportError
      },
    }
  })
  try {
    const lifetime = await enableBrowser(
      {
        control,
        dispose() {
          disposed.push('app')
        },
      },
      {
        connection: {
          port: broker.port,
          token: broker.token,
          instanceId: 'cleanup',
          platform: 'web',
        },
        resources: [
          {
            dispose() {
              disposed.push('first')
              throw resourceError
            },
          },
          {
            dispose() {
              disposed.push('second')
            },
          },
        ],
      },
    )
    await expect(lifetime.dispose()).rejects.toMatchObject({
      errors: [transportError, resourceError],
    })
    await lifetime.dispose()
    expect(disposed).toEqual(['transport', 'first', 'second', 'app'])
  } finally {
    await broker.dispose()
  }
})

test('browser enable releases an acquired transport when page registration fails', async () => {
  const broker = await startBroker({ stateFile: false })
  const page = new EventTarget()
  const original = new Error('page registration failed')
  vi.spyOn(page, 'addEventListener').mockImplementation(() => {
    throw original
  })
  vi.stubGlobal('window', page)
  const disposed: string[] = []
  const control = new Control({ app: 'failed' })
  vi.spyOn(control, 'expose').mockImplementation(async (transport) => {
    const acquired = await transport.expose(control)
    return {
      async dispose() {
        disposed.push('transport')
        await acquired.dispose()
      },
    }
  })
  try {
    await expect(
      enableBrowser(
        {
          control,
          dispose() {
            disposed.push('app')
          },
        },
        {
          connection: {
            port: broker.port,
            token: broker.token,
            instanceId: 'failed',
            platform: 'web',
          },
          resources: [
            {
              dispose() {
                disposed.push('resource')
              },
            },
          ],
        },
      ),
    ).rejects.toBe(original)
    expect(disposed).toEqual(['transport', 'resource', 'app'])
    const client = createClient(await brokerConnection({ port: broker.port, token: broker.token }))
    try {
      expect(await client.call('broker.ls')).toEqual([])
    } finally {
      await client.dispose()
    }
  } finally {
    vi.unstubAllGlobals()
    await broker.dispose()
  }
})
