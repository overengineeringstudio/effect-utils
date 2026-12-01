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
  const cleanup = async () => {
    if (disposed === true) return
    disposed = true
    for (const resource of resources) {
      // eslint-disable-next-line no-await-in-loop -- Dispose resources in their declared ownership order.
      await resource.dispose()
    }
    app.dispose()
  }
  if (options.connection === undefined && Reflect.get(globalThis, '__APPCTL_DEV__') !== true)
    return { dispose: cleanup }
  const connect = async () => {
    if (options.connection !== undefined) return options.connection
    const url = new URL('/@appctl/owner.json', location.href)
    url.searchParams.set('app', app.control.identity.app)
    const response = await fetch(url, { cache: 'no-store', credentials: 'same-origin' })
    if (response.ok === false) throw new Error('appctl owner config failed: ' + response.status)
    return decodeOwnerConfig(await response.json())
  }
  const transport = await app.control.expose(broker(await connect()))
  const resource = {
    async dispose() {
      if (disposed === true) return
      if (typeof window !== 'undefined') window.removeEventListener('pagehide', stop)
      await transport.dispose()
      await cleanup()
    },
  }
  const stop = () => {
    void resource.dispose()
  }
  if (typeof window !== 'undefined') window.addEventListener('pagehide', stop, { once: true })
  return resource
}
