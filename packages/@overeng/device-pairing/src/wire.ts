import { Schema } from 'effect'

// Only JSON-portable checks belong here: conformance/generate.mjs rejects other constructs.
/** A canonical unpadded 32-byte base64url secret. */
export const Secret = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9_-]{43}$(?![\s\S])/u))
/** A lowercase UUID wire identifier. */
export const Id = Schema.String.check(
  Schema.isPattern(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$(?![\s\S])/u),
)
/** A nonnegative safe-integer Unix timestamp in milliseconds. */
export const Epoch = Schema.Number.check(
  Schema.isInt(),
  Schema.isGreaterThanOrEqualTo(0),
  Schema.isLessThanOrEqualTo(Number.MAX_SAFE_INTEGER),
)
// sha256: + base64url(SHA-256(raw 32-byte node public key)), without padding.
/** A canonical SHA-256 public-key fingerprint. */
export const Fingerprint = Schema.String.check(
  Schema.isPattern(/^sha256:[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$(?![\s\S])/u),
)
/** An HTTPS authority or loopback HTTP endpoint. */
export const HttpsEndpoint = Schema.Struct({ kind: Schema.Literal('https'), url: Schema.String })
/** An iroh peer identity with routing and media hints. */
export const IrohEndpoint = Schema.Struct({
  kind: Schema.Literal('iroh'),
  nodeId: Schema.String.check(Schema.isPattern(/^[0-9a-f]{64}$(?![\s\S])/u)),
  fingerprint: Fingerprint,
  ticket: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(2048)),
  mediaUrl: Schema.String,
})
/** Decoded IrohEndpoint wire value. */
export type IrohEndpoint = typeof IrohEndpoint.Type
/** A fabric node with a pinned identity. */
export const FabricEndpoint = Schema.Struct({
  kind: Schema.Literal('fabric'),
  node: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(200)),
  fingerprint: Fingerprint,
})
/** The supported pairing carrier endpoints. */
export const Endpoint = Schema.Union([HttpsEndpoint, IrohEndpoint, FabricEndpoint])
/** The versioned, short-lived pairing invitation envelope. */
export const Invitation = Schema.Struct({
  type: Schema.Literal('device-pairing.invitation'),
  version: Schema.Literal(1),
  app: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(200)),
  id: Id,
  code: Secret,
  expiresAt: Epoch,
  endpoints: Schema.NonEmptyArray(Endpoint),
})
/** Decoded Invitation wire value. */
export type Invitation = typeof Invitation.Type
/** The idempotent device redemption request. */
export const Redeem = Schema.Struct({
  id: Id,
  code: Secret,
  requestId: Secret,
  deviceId: Id,
  name: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(80)),
})
/** Decoded Redeem wire value. */
export type Redeem = typeof Redeem.Type
/** The issued device credential and bound endpoint. */
export const Redeemed = Schema.Struct({ deviceId: Id, token: Secret, endpoint: Endpoint })
/** Decoded Redeemed wire value. */
export type Redeemed = typeof Redeemed.Type
/** Decoded Endpoint wire value. */
export type Endpoint = typeof Endpoint.Type
/** The closed schemas projected into cross-language validators. */
export const wireSchemas = {
  HttpsEndpoint,
  IrohEndpoint,
  FabricEndpoint,
  Endpoint,
  Invitation,
  Redeem,
  Redeemed,
}
/** Reject unknown fields at wire boundaries. */
export const strict = { onExcessProperty: 'error' } as const

/** An invitation or endpoint failed validation. */
export class InvalidInvitation extends Schema.TaggedError<InvalidInvitation>()(
  'InvalidInvitation',
  {},
) {}

/** Enforce safe authority and media origins. */
export const validateEndpoint = (endpoint: Endpoint): void => {
  if (endpoint.kind === 'fabric') return
  const endpointUrl = endpoint.kind === 'iroh' ? endpoint.mediaUrl : endpoint.url
  if (
    /^(https|http):\/\/[a-z0-9.-]+(?::[0-9]{1,5})?(?:\/[A-Za-z0-9/_-]*)?$/u.test(endpointUrl) ===
    false
  )
    throw new InvalidInvitation({})
  const url = new URL(endpointUrl)
  if (
    url.protocol !== 'https:' &&
    (url.protocol === 'http:' && (url.hostname === '127.0.0.1' || url.hostname === 'localhost')) ===
      false
  )
    throw new InvalidInvitation({})
  if (url.port !== '' && (Number(url.port) < 1 || Number(url.port) > 65535))
    throw new InvalidInvitation({})
}

/** Parse raw JSON or a canonical app-scheme://pair?payload=base64url(JSON) URI. */
export const parseInvitation = ({
  input,
  expectedApp,
  now,
  scheme,
}: {
  input: string
  expectedApp: string
  now: number
  scheme: string
}): Invitation => {
  try {
    if (typeof scheme !== 'string') throw new InvalidInvitation({})
    let json = input
    if (input.trimStart().startsWith('{') === false) {
      if (input.length > 6000) throw new InvalidInvitation({})
      const uri = new URL(input)
      const payload = uri.searchParams.get('payload')
      if (
        uri.protocol !== `${scheme}:` ||
        uri.hostname !== 'pair' ||
        uri.pathname !== '' ||
        uri.hash !== '' ||
        uri.username !== '' ||
        uri.password !== '' ||
        uri.port !== '' ||
        [...uri.searchParams.keys()].length !== 1 ||
        payload === null ||
        /^[A-Za-z0-9_-]+$/u.test(payload) === false ||
        payload.length % 4 === 1
      )
        throw new InvalidInvitation({})
      const bytes = Uint8Array.from(atob(payload.replaceAll('-', '+').replaceAll('_', '/')), (c) =>
        c.charCodeAt(0),
      )
      if (
        btoa(String.fromCharCode(...bytes))
          .replaceAll('+', '-')
          .replaceAll('/', '_')
          .replace(/=+$/u, '') !== payload
      )
        throw new InvalidInvitation({})
      json = new TextDecoder('utf-8', { fatal: true }).decode(bytes)
    }
    if (
      new TextEncoder().encode(json).length > 4096 ||
      Number.isSafeInteger(now) === false ||
      now < 0
    )
      throw new InvalidInvitation({})
    const invitation = Schema.decodeSync(Schema.fromJsonString(Invitation), strict)(json)
    if (
      invitation.app !== expectedApp ||
      invitation.expiresAt <= now ||
      invitation.expiresAt - now > 300_000
    )
      throw new InvalidInvitation({})
    for (const endpoint of invitation.endpoints) validateEndpoint(endpoint)
    return invitation
  } catch {
    throw new InvalidInvitation({})
  }
}

/** Encode a validated invitation into its canonical app URI. */
export const encodeInvitationUri = ({
  invitation,
  scheme,
}: {
  invitation: Invitation
  scheme: string
}): string => {
  if (typeof scheme !== 'string' || /^[a-z][a-z0-9+.-]*$/u.test(scheme) === false)
    throw new InvalidInvitation({})
  const checked = Schema.decodeSync(Invitation, strict)(invitation)
  const bytes = new TextEncoder().encode(JSON.stringify(checked))
  if (bytes.length > 4096) throw new InvalidInvitation({})
  const payload = btoa(String.fromCharCode(...bytes))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replace(/=+$/u, '')
  return `${scheme}://pair?payload=${payload}`
}

/** Web Crypto keeps public-key hashing available in browsers without Node imports. */
export const fingerprint = async (rawNodePublicKey: Uint8Array<ArrayBuffer>): Promise<string> => {
  if (rawNodePublicKey.byteLength !== 32) throw new InvalidInvitation({})
  const digest = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', rawNodePublicKey))
  return `sha256:${btoa(String.fromCharCode(...digest))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replace(/=+$/u, '')}`
}
