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
