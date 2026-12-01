import { Schema } from 'effect'

// Only JSON-portable checks belong here: conformance/generate.mjs rejects other constructs.
export const Secret = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9_-]{43}$(?![\s\S])/u))
export const Id = Schema.String.check(Schema.isPattern(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$(?![\s\S])/u))
export const Epoch = Schema.Number.check(Schema.isInt(), Schema.isGreaterThanOrEqualTo(0), Schema.isLessThanOrEqualTo(Number.MAX_SAFE_INTEGER))
// sha256: + base64url(SHA-256(raw 32-byte node public key)), without padding.
export const Fingerprint = Schema.String.check(Schema.isPattern(/^sha256:[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$(?![\s\S])/u))
export const HttpsEndpoint = Schema.Struct({ kind: Schema.Literal('https'), url: Schema.String })
export const IrohEndpoint = Schema.Struct({ kind: Schema.Literal('iroh'), nodeId: Schema.String.check(Schema.isPattern(/^[0-9a-f]{64}$(?![\s\S])/u)), fingerprint: Fingerprint })
export const FabricEndpoint = Schema.Struct({ kind: Schema.Literal('fabric'), node: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(200)), fingerprint: Fingerprint })
export const Endpoint = Schema.Union([HttpsEndpoint, IrohEndpoint, FabricEndpoint])
export const Invitation = Schema.Struct({
  type: Schema.Literal('device-pairing.invitation'), version: Schema.Literal(1),
  app: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(200)),
  id: Id, code: Secret, expiresAt: Epoch, endpoints: Schema.NonEmptyArray(Endpoint),
})
export type Invitation = typeof Invitation.Type
export const Redeem = Schema.Struct({ id: Id, code: Secret, requestId: Secret, deviceId: Id, name: Schema.String.check(Schema.isMinCodePoints(1), Schema.isMaxCodePoints(80)) })
export type Redeem = typeof Redeem.Type
export const Redeemed = Schema.Struct({ deviceId: Id, token: Secret, endpoint: Endpoint })
export type Redeemed = typeof Redeemed.Type
export type Endpoint = typeof Endpoint.Type
export const wireSchemas = { HttpsEndpoint, IrohEndpoint, FabricEndpoint, Endpoint, Invitation, Redeem, Redeemed }
export const strict = { onExcessProperty: 'error' } as const

export class InvalidInvitation extends Schema.TaggedError<InvalidInvitation>()('InvalidInvitation', {}) {}

export const validateEndpoint = (endpoint: Endpoint): void => {
  if (endpoint.kind !== 'https') return
  if (!/^(https|http):\/\/[a-z0-9.-]+(?::[0-9]{1,5})?(?:\/[A-Za-z0-9/_-]*)?$/u.test(endpoint.url)) throw new InvalidInvitation({})
  const url = new URL(endpoint.url)
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && (url.hostname === '127.0.0.1' || url.hostname === 'localhost'))) throw new InvalidInvitation({})
  if (url.port && (Number(url.port) < 1 || Number(url.port) > 65535)) throw new InvalidInvitation({})
}

/** Parse raw JSON or a canonical app-scheme://pair?payload=base64url(JSON) URI. */
export const parseInvitation = (input: string, expectedApp: string, now: number, scheme = 'infodiet'): Invitation => {
  try {
    let json = input
    if (!input.trimStart().startsWith('{')) {
      if (input.length > 6000) throw new InvalidInvitation({})
      const uri = new URL(input)
      const payload = uri.searchParams.get('payload')
      if (uri.protocol !== `${scheme}:` || uri.hostname !== 'pair' || uri.pathname !== '' || uri.hash !== '' ||
        uri.username !== '' || uri.password !== '' || uri.port !== '' ||
        [...uri.searchParams.keys()].length !== 1 || payload === null ||
        !/^[A-Za-z0-9_-]+$/u.test(payload) || payload.length % 4 === 1) throw new InvalidInvitation({})
      const bytes = Uint8Array.from(atob(payload.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0))
      if (btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/u, '') !== payload) throw new InvalidInvitation({})
      json = new TextDecoder('utf-8', { fatal: true }).decode(bytes)
    }
    if (new TextEncoder().encode(json).length > 4096 || !Number.isSafeInteger(now) || now < 0) throw new InvalidInvitation({})
    const invitation = Schema.decodeUnknownSync(Schema.fromJsonString(Invitation), strict)(json)
    if (invitation.app !== expectedApp || invitation.expiresAt <= now || invitation.expiresAt - now > 300_000) throw new InvalidInvitation({})
    for (const endpoint of invitation.endpoints) validateEndpoint(endpoint)
    return invitation
  } catch {
    throw new InvalidInvitation({})
  }
}

export const encodeInvitationUri = (invitation: Invitation, scheme = 'infodiet'): string => {
  if (!/^[a-z][a-z0-9+.-]*$/u.test(scheme)) throw new InvalidInvitation({})
  const checked = Schema.decodeUnknownSync(Invitation, strict)(invitation)
  const bytes = new TextEncoder().encode(JSON.stringify(checked))
  if (bytes.length > 4096) throw new InvalidInvitation({})
  const payload = btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/u, '')
  return `${scheme}://pair?payload=${payload}`
}

/** Web Crypto keeps public-key hashing available in browsers without Node imports. */
export const fingerprint = async (rawNodePublicKey: Uint8Array<ArrayBuffer>): Promise<string> => {
  if (rawNodePublicKey.byteLength !== 32) throw new InvalidInvitation({})
  const digest = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', rawNodePublicKey))
  return `sha256:${btoa(String.fromCharCode(...digest)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/u, '')}`
}
