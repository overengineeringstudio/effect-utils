import { Schema } from 'effect'

import { decode } from './protocol.ts'
/** Coordinates used by the broker to attach to an application's UI. */
export const UiAttach = Schema.Struct({ endpoint: Schema.String, targetId: Schema.String })
/** Validated broker discovery and owner registration configuration. */
export const OwnerConfig = Schema.Struct({
  port: Schema.Finite,
  token: Schema.String,
  instanceId: Schema.String,
  platform: Schema.String,
  uiAttach: Schema.optional(UiAttach),
})
export type OwnerConfig = typeof OwnerConfig.Type
/** Decodes owner configuration at the discovery boundary. */
export const decodeOwnerConfig = (value: unknown): OwnerConfig => decode(OwnerConfig, value)
