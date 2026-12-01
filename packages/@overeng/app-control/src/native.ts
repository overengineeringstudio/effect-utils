import { lstat, readFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { UiAttach, decodeOwnerConfig, type OwnerConfig } from './config.ts'
import { ControlError, Discovery, decode } from './protocol.ts'
import type { Control, Disposable } from './registry.ts'
import { broker } from './transports/broker-client.ts'

const currentUid = (): number => {
  const uid = process.getuid?.()
  if (uid === undefined)
    throw new ControlError('BrokerUnavailable', 'Private broker discovery requires a user UID')
  return uid
}

/** Resolves the shared native/broker discovery location without loading the broker server. */
export const statePath = (env: NodeJS.ProcessEnv = process.env): string =>
  join(
    env.XDG_RUNTIME_DIR ?? tmpdir(),
    env.XDG_RUNTIME_DIR === undefined ? `appctl-${currentUid()}` : 'appctl',
    'broker.json',
  )

/** Rejects pre-existing discovery directories that another user could control or inspect. */
export const validateStateDirectory = async (path: string): Promise<void> => {
  const directory = await lstat(dirname(path))
  if (
    directory.isDirectory() === false ||
    directory.uid !== currentUid() ||
    (directory.mode & 0o777) !== 0o700
  )
    throw new ControlError(
      'BrokerUnavailable',
      'Broker discovery directory must be owned by the current user with mode 0700',
    )
}

/** Reads caller-owned explicit state or validates private default discovery before loading it. */
export const readDiscovery = async ({
  stateFile,
  env = process.env,
}: { stateFile?: string | undefined; env?: NodeJS.ProcessEnv } = {}) => {
  const state = stateFile ?? statePath(env)
  if (stateFile === undefined) {
    await validateStateDirectory(state)
    const file = await lstat(state)
    if (file.isFile() === false || file.uid !== currentUid() || (file.mode & 0o077) !== 0)
      throw new ControlError(
        'BrokerUnavailable',
        'Broker discovery file must be private and owned by the current user',
      )
  }
  return decode(Discovery, JSON.parse(await readFile(state, 'utf8')))
}

/** Loads broker discovery and native owner identity from the launch environment. */
// eslint-disable-next-line overeng/named-args -- Preserve the public app-plus-options API.
export const ownerConfig = async (
  app: string,
  options: { env?: NodeJS.ProcessEnv; uiAttach?: OwnerConfig['uiAttach']; platform?: string } = {},
): Promise<OwnerConfig> => {
  const env = options.env ?? process.env
  const discovery = await readDiscovery({ stateFile: env.APPCTL_STATE, env })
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
