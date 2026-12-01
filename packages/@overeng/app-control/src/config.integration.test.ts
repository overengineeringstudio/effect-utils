import { unlink } from 'node:fs/promises'
import { createServer, type RequestListener } from 'node:http'

import { test, expect } from 'vitest'

import { startBroker } from './broker.ts'
import { enable as enableBrowser } from './enable.ts'
import { ownerConfig, enable as enableNative } from './native.ts'
import { Control } from './registry.ts'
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
