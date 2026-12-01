import { readFile } from 'node:fs/promises'

import { UiAttach, decodeOwnerConfig, type OwnerConfig } from './config.ts'
import { Discovery, decode } from './protocol.ts'
import type { Control, Disposable } from './registry.ts'
import { broker } from './transports/broker-client.ts'
/** Loads broker discovery and native owner identity from the launch environment. */
// eslint-disable-next-line overeng/named-args -- Preserve the public app-plus-options API.
export const ownerConfig = async (
  app: string,
  options: { env?: NodeJS.ProcessEnv; uiAttach?: OwnerConfig['uiAttach']; platform?: string } = {},
): Promise<OwnerConfig> => {
  const env = options.env ?? process.env
  const state = env.APPCTL_STATE ?? (env.XDG_RUNTIME_DIR ?? '/tmp') + '/appctl/broker.json'
  const discovery = decode(Discovery, JSON.parse(await readFile(state, 'utf8')))
  const uiAttach =
    options.uiAttach ??
    (env.APPCTL_UI_ATTACH !== undefined && env.APPCTL_UI_ATTACH !== ''
      ? decode(UiAttach, JSON.parse(env.APPCTL_UI_ATTACH))
      : undefined)
  return decodeOwnerConfig({
    ...discovery,
    instanceId: env.APPCTL_INSTANCE ?? app + '-' + process.pid,
    platform: options.platform ?? process.platform,
    ...(uiAttach !== undefined ? { uiAttach } : {}),
  })
}
/** Exposes native controls in development and owns their disposal. */
// eslint-disable-next-line overeng/named-args -- Preserve the public app-plus-options API.
export const enable = async (
  app: { control: Control; dispose(): void },
  options: { development?: boolean; platform?: string } = {},
): Promise<Disposable | undefined> => {
  if ((options.development ?? process.env.NODE_ENV === 'development') === false) return undefined
  const config = await ownerConfig(app.control.identity.app, options)
  const transport = await app.control.expose(broker(config))
  let disposed = false
  return {
    async dispose() {
      if (disposed === true) return
      disposed = true
      await transport.dispose()
      app.dispose()
    },
  }
}
