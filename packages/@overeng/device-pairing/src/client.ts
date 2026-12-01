import { Schema } from 'effect'
import { InvalidInvitation, Redeem, Redeemed, parseInvitation, strict, validateEndpoint, type Endpoint } from './wire.ts'

export { parseInvitation, encodeInvitationUri, fingerprint } from './wire.ts'

export interface PairingTransport {
  /** Must prove this endpoint's TLS/peer identity before transmitting the code. */
  readonly redeem: (endpoint: Endpoint, request: Redeem) => Promise<unknown>
}
export interface PendingRedemption {
  readonly invitationId: string
  readonly request: Redeem
  readonly endpoint: Endpoint
}
export interface DeviceCredentialStore {
  /** Atomically persist before returning; concurrent callers for this invite get the same record. */
  readonly loadOrCreatePending: (candidate: PendingRedemption) => Promise<PendingRedemption>
  /** Atomically save credentials and remove pending only after durable credential storage succeeds. */
  readonly complete: (pending: PendingRedemption, credential: Redeemed) => Promise<void>
}
export interface PairingClientPorts {
  readonly transport: PairingTransport
  readonly credentials: DeviceCredentialStore
  readonly now: () => number
  /** Cryptographically random 32-byte, unpadded base64url request identifier. */
  readonly requestId: () => string
}

/** No implicit retry/fallback: callers retry with the durable, identical request. */
export const makePairingClient = (ports: PairingClientPorts): {
  readonly redeem: (input: string, expectedApp: string, deviceId: string, name: string) => Promise<Redeemed>
  /** Recover an ambiguous response from durable state even after invitation expiry. */
  readonly resume: (pending: PendingRedemption) => Promise<Redeemed>
} => {
  const resume = async (pending: PendingRedemption): Promise<Redeemed> => {
    const request = Schema.decodeUnknownSync(Redeem, strict)(pending.request)
    const endpoint = pending.endpoint
    validateEndpoint(endpoint)
    if (pending.invitationId !== request.id || endpoint.kind !== 'https') throw new InvalidInvitation({})
    const credential = Schema.decodeUnknownSync(Redeemed, strict)(await ports.transport.redeem(endpoint, request))
    validateEndpoint(credential.endpoint)
    if (credential.deviceId !== request.deviceId || credential.endpoint.kind !== 'https' || credential.endpoint.url !== endpoint.url) throw new InvalidInvitation({})
    await ports.credentials.complete(pending, credential)
    return credential
  }
  return {
    resume,
    redeem: async (input, expectedApp, deviceId, name) => {
      const invitation = parseInvitation(input, expectedApp, ports.now())
      const candidate = Schema.decodeUnknownSync(Redeem, strict)({
        id: invitation.id, code: invitation.code, requestId: ports.requestId(), deviceId, name,
      })
      const endpoint = invitation.endpoints.find((value) => value.kind === 'https')
      if (endpoint === undefined) throw new InvalidInvitation({})
      const pending = await ports.credentials.loadOrCreatePending({ invitationId: invitation.id, request: candidate, endpoint })
      const request = Schema.decodeUnknownSync(Redeem, strict)(pending.request)
      if (pending.invitationId !== invitation.id || request.id !== invitation.id || request.code !== invitation.code || request.deviceId !== deviceId || request.name !== name) throw new InvalidInvitation({})
      if (pending.endpoint.kind !== 'https' || pending.endpoint.url !== endpoint.url) throw new InvalidInvitation({})
      return resume(pending)
    },
  }
}
