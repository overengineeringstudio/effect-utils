import { Data, Effect, Schema } from 'effect'
import qr from 'qrcode-terminal'

import { Invitation, strict } from './wire.ts'

/** Canonical invitation URI encoder. */
export { encodeInvitationUri } from './wire.ts'

/** Terminal QR generation failed. */
export class TerminalQrError extends Data.TaggedError('TerminalQrError')<{
  readonly cause: unknown
}> {}

/** Returns a real QR; never writes to stdout (so JSON output remains machine-readable). */
export const renderTerminalQr = (uri: string): Effect.Effect<string, TerminalQrError> =>
  Effect.try({
    try: () => {
      let rendered = ''
      qr.generate(uri, { small: true }, (value) => {
        rendered = value
      })
      return rendered
    },
    catch: (cause) => new TerminalQrError({ cause }),
  })
/** Only the invitation is serialized here, never device bearer credentials. */
export const invitationJson = (invitation: Invitation): string =>
  JSON.stringify(Schema.decodeSync(Invitation, strict)(invitation))
