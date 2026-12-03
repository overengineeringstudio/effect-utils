import { decodeOwnerConfig } from './config.ts'
import type { OwnerConfig } from './config.ts'
import type { Control, Disposable } from './registry.ts'
import { broker } from './transports/broker-client.ts'
export { broker } from './transports/broker-client.ts'
export { poll } from './poll.ts'

/** Resources are owned even in production, where the development transport stays disabled. */
// eslint-disable-next-line overeng/named-args -- Preserve the public app-plus-options API.
export const enable = async (
  app: { control: Control; dispose(): void },
  options: { resources?: readonly Disposable[]; connection?: OwnerConfig } = {},
): Promise<Disposable> => {
  const resources = options.resources ?? []
  let disposed = false
  let transport: Disposable | undefined
  const page = typeof window === 'undefined' ? undefined : window
  const stop = () => {
    void cleanup()
  }
  const cleanup = async (): Promise<void> => {
    if (disposed === true) return
    disposed = true
    const errors: unknown[] = []
    try {
      page?.removeEventListener('pagehide', stop)
    } catch (error) {
      errors.push(error)
    }
    for (const resource of [...(transport === undefined ? [] : [transport]), ...resources, app]) {
      try {
        // eslint-disable-next-line no-await-in-loop -- Dispose resources in their declared ownership order.
        await resource.dispose()
      } catch (error) {
        errors.push(error)
      }
    }
    if (errors.length > 0) throw new AggregateError(errors, 'appctl cleanup failed')
  }
  if (options.connection === undefined && Reflect.get(globalThis, '__APPCTL_DEV__') !== true)
    return { dispose: cleanup }
  try {
    let connection = options.connection
    if (connection === undefined) {
      const url = new URL('/@appctl/owner.json', location.href)
      url.searchParams.set('app', app.control.identity.app)
      const response = await fetch(url, { cache: 'no-store', credentials: 'same-origin' })
      if (response.ok === false) throw new Error('appctl owner config failed: ' + response.status)
      const config = decodeOwnerConfig(await response.json())
      // Keep identity across repeated enables/HMR in one page, never across pages sharing Vite.
      const owner = page ?? globalThis
      const key = Symbol.for('@overeng/app-control/page-id')
      let pageId: unknown = Reflect.get(owner, key)
      if (typeof pageId !== 'string') {
        pageId = crypto.randomUUID()
        Reflect.set(owner, key, pageId)
      }
      connection = { ...config, instanceId: `${config.instanceId}-${pageId}` }
    }
    transport = await app.control.expose(broker(connection))
    page?.addEventListener('pagehide', stop, { once: true })
    return { dispose: cleanup }
  } catch (error) {
    let failures: [unknown, unknown] | undefined
    try {
      await cleanup()
    } catch (cleanupError) {
      failures = [error, cleanupError]
    }
    if (failures !== undefined)
      throw new AggregateError(failures, 'appctl enable and cleanup failed', { cause: error })
    throw error
  }
}
