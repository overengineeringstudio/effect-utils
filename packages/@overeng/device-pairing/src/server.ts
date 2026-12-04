import {
  createHash,
  randomBytes,
  randomUUID,
  timingSafeEqual,
  createCipheriv,
  createDecipheriv,
} from 'node:crypto'

import { Data, Effect, Schema } from 'effect'

import type { PairingDatabase, PairingStore } from './sqlite.ts'
import { Endpoint, Redeem, strict, validateEndpoint, type Invitation } from './wire.ts'

/** A uniform authority failure without credential details. */
export class PairingError extends Data.TaggedError('PairingError')<{
  readonly code:
    | 'unauthorized'
    | 'invalid_invite'
    | 'invalid_request'
    | 'rate_limited'
    | 'temporarily_unavailable'
}> {}
const hash = (text: string): string => createHash('sha256').update(text).digest('hex')
const secret = (): string => randomBytes(32).toString('base64url')
const equal = ({ a, b }: { a: string; b: string }): boolean =>
  a.length === b.length && timingSafeEqual(Buffer.from(a), Buffer.from(b))
/** Routing hints may rotate; the authenticated authority and media origin may not. */
export const sameEndpoint = ({
  issued,
  carrier,
}: {
  issued: Endpoint
  carrier: Endpoint
}): boolean => {
  if (issued.kind === 'https') return carrier.kind === 'https' && issued.url === carrier.url
  if (issued.kind === 'iroh')
    return (
      carrier.kind === 'iroh' &&
      issued.nodeId === carrier.nodeId &&
      issued.fingerprint === carrier.fingerprint &&
      issued.mediaUrl === carrier.mediaUrl
    )
  return (
    carrier.kind === 'fabric' &&
    issued.node === carrier.node &&
    issued.fingerprint === carrier.fingerprint
  )
}
/** Application authority and receipt encryption configuration. */
export interface PairingOptions {
  readonly app: string
  readonly endpoint: string
  readonly receiptKey: Uint8Array
  readonly platform?: string
  readonly now?: () => number
}
/** Transactional invitation, credential, and revocation authority. */
export class PairingService {
  private readonly now: () => number
  readonly store: PairingStore
  readonly options: PairingOptions
  constructor({ store, options }: { store: PairingStore; options: PairingOptions }) {
    this.store = store
    this.options = options
    if (options.receiptKey.byteLength !== 32) throw new PairingError({ code: 'invalid_request' })
    this.now = options.now ?? Date.now
    const endpoint = this.defaultEndpoint()
    validateEndpoint(endpoint)
    store.transaction((db) => {
      db.prepare('UPDATE pairing_invitations SET endpoint=? WHERE endpoint IS NULL').run(
        JSON.stringify(endpoint),
      )
    })
  }
  private defaultEndpoint(): Endpoint {
    return { kind: 'https', url: this.options.endpoint }
  }
  private operation<T>(
    body: (args: { db: PairingDatabase; now: number }) => T,
  ): Effect.Effect<T, PairingError> {
    return Effect.try({
      try: () =>
        this.store.transaction((db) => {
          const now = this.now()
          return body({ db, now })
        }),
      catch: (error) =>
        error instanceof PairingError
          ? error
          : new PairingError({ code: 'temporarily_unavailable' }),
    })
  }
  purge(): Effect.Effect<void, PairingError> {
    return this.operation(({ db, now }) => {
      db.prepare('UPDATE pairing_invitations SET receipt=NULL WHERE receipt_until<=?').run(now)
      db.prepare(
        'DELETE FROM pairing_invitations WHERE expires_at<? AND (receipt_until IS NULL OR receipt_until<?)',
      ).run(now - 600_000, now)
    })
  }
  private active({ db, device }: { db: PairingDatabase; device: string }): void {
    if (
      db.prepare('SELECT id FROM pairing_devices WHERE id=? AND revoked_at IS NULL').get(device) ===
      undefined
    )
      throw new PairingError({ code: 'unauthorized' })
  }
  /** Import exactly once: restarting with old environment must never resurrect revoked devices. */
  migrate(tokens: Readonly<Record<string, string>>): Effect.Effect<void, PairingError> {
    return this.operation(({ db, now }) => {
      if (
        db.prepare("SELECT id FROM pairing_migrations WHERE id='static-tokens-v1'").get() !==
        undefined
      )
        return
      for (const [id, token] of Object.entries(tokens)) {
        if (id === '' || token === '') throw new PairingError({ code: 'invalid_request' })
        db.prepare('INSERT OR IGNORE INTO pairing_devices VALUES (?,?,?,?,?,?,NULL,NULL)').run(
          id,
          id,
          'migrated',
          hash(token),
          now,
          now,
        )
      }
      if (Object.keys(tokens).length > 0)
        db.prepare("INSERT INTO pairing_migrations VALUES ('static-tokens-v1')").run()
    })
  }
  authenticate({
    device,
    token,
  }: {
    device: string
    token: string
  }): Effect.Effect<boolean, PairingError> {
    return this.operation(({ db, now }) => {
      const row = db
        .prepare('SELECT token_hash FROM pairing_devices WHERE id=? AND revoked_at IS NULL')
        .get(device)
      if (row === undefined || equal({ a: String(row.token_hash), b: hash(token) }) === false)
        return false
      db.prepare('UPDATE pairing_devices SET last_seen_at=? WHERE id=?').run(now, device)
      return true
    })
  }
  issue({
    sponsor,
    endpoint = this.defaultEndpoint(),
  }: {
    sponsor: string
    endpoint?: Endpoint
  }): Effect.Effect<Invitation, PairingError> {
    return this.operation(({ db, now }) => {
      let issued: Endpoint
      try {
        issued = Schema.decodeSync(Endpoint, strict)(endpoint)
        validateEndpoint(issued)
      } catch {
        throw new PairingError({ code: 'invalid_request' })
      }
      this.active({ db, device: sponsor })
      const count = Number(
        db
          .prepare(
            "SELECT count(*) AS n FROM pairing_audit WHERE actor=? AND action='invite' AND at>?",
          )
          .get(sponsor, now - 60_000)?.n ?? 0,
      )
      if (count >= 20) throw new PairingError({ code: 'rate_limited' })
      const id = randomUUID(),
        code = secret(),
        expiresAt = now + 300_000
      db.prepare(
        'INSERT INTO pairing_invitations(id,code_hash,expires_at,sponsor,endpoint) VALUES (?,?,?,?,?)',
      ).run(id, hash(code), expiresAt, sponsor, JSON.stringify(issued))
      db.prepare('INSERT INTO pairing_audit(at,actor,action,subject) VALUES (?,?,?,?)').run(
        now,
        sponsor,
        'invite',
        id,
      )
      return {
        type: 'device-pairing.invitation',
        version: 1,
        app: this.options.app,
        id,
        code,
        expiresAt,
        endpoints: [issued],
      }
    })
  }
  redeem({
    input,
    expectedEndpoint = this.defaultEndpoint(),
  }: {
    input: unknown
    expectedEndpoint?: Endpoint
  }) {
    return Effect.gen({ self: this }, function* () {
      const request = yield* Schema.decodeUnknownEffect(
        Redeem,
        strict,
      )(input).pipe(Effect.mapError(() => new PairingError({ code: 'invalid_invite' })))
      return yield* this.operation(({ db, now }) => {
        const fail = (): never => {
          throw new PairingError({ code: 'invalid_invite' })
        }
        const invitation = db
          .prepare('SELECT * FROM pairing_invitations WHERE id=?')
          .get(request.id)
        if (
          invitation === undefined ||
          equal({ a: String(invitation.code_hash), b: hash(request.code) }) === false
        )
          return fail()
        const endpoint = Schema.decodeUnknownSync(
          Schema.fromJsonString(Endpoint),
          strict,
        )(invitation.endpoint)
        validateEndpoint(endpoint)
        if (sameEndpoint({ issued: endpoint, carrier: expectedEndpoint }) === false) return fail()
        const sponsor = db
          .prepare('SELECT id FROM pairing_devices WHERE id=? AND revoked_at IS NULL')
          .get(String(invitation.sponsor))
        if (sponsor === undefined) return fail()
        const requestHash = hash(
          JSON.stringify([request.requestId, request.deviceId, request.name]),
        )
        if (invitation.redeemed_device !== null) {
          if (
            invitation.request_hash !== requestHash ||
            Number(invitation.receipt_until) <= now ||
            typeof invitation.receipt !== 'string'
          )
            return fail()
          if (
            db
              .prepare('SELECT id FROM pairing_devices WHERE id=? AND revoked_at IS NULL')
              .get(request.deviceId) === undefined
          )
            return fail()
          try {
            const data = Buffer.from(invitation.receipt, 'base64url')
            const cipher = createDecipheriv(
              'aes-256-gcm',
              this.options.receiptKey,
              data.subarray(0, 12),
            )
            cipher.setAAD(Buffer.from(request.id))
            cipher.setAuthTag(data.subarray(12, 28))
            const token = Buffer.concat([
              cipher.update(data.subarray(28)),
              cipher.final(),
            ]).toString('utf8')
            const current = db
              .prepare('SELECT token_hash FROM pairing_devices WHERE id=? AND revoked_at IS NULL')
              .get(request.deviceId)
            if (
              current === undefined ||
              equal({ a: String(current.token_hash), b: hash(token) }) === false
            )
              return fail()
            return { deviceId: request.deviceId, token, endpoint }
          } catch {
            return fail()
          }
        }
        if (Number(invitation.expires_at) <= now) return fail()
        const token = secret(),
          nonce = randomBytes(12)
        const cipher = createCipheriv('aes-256-gcm', this.options.receiptKey, nonce)
        cipher.setAAD(Buffer.from(request.id))
        const ciphertext = Buffer.concat([cipher.update(token, 'utf8'), cipher.final()])
        const receipt = Buffer.concat([nonce, cipher.getAuthTag(), ciphertext]).toString(
          'base64url',
        )
        // A fresh sponsored invitation also recovers a stable install whose receipt/key was lost.
        db.prepare(`INSERT INTO pairing_devices VALUES (?,?,?,?,?,?,?,NULL)
          ON CONFLICT(id) DO UPDATE SET name=excluded.name,platform=excluded.platform,token_hash=excluded.token_hash,
          last_seen_at=excluded.last_seen_at,sponsor=excluded.sponsor,revoked_at=NULL`).run(
          request.deviceId,
          request.name,
          this.options.platform ?? 'unknown',
          hash(token),
          now,
          now,
          String(invitation.sponsor),
        )
        db.prepare('UPDATE pairing_invitations SET receipt=NULL WHERE redeemed_device=?').run(
          request.deviceId,
        )
        db.prepare(
          'UPDATE pairing_invitations SET redeemed_device=?,request_hash=?,receipt=?,receipt_until=? WHERE id=?',
        ).run(request.deviceId, requestHash, receipt, now + 600_000, request.id)
        db.prepare('INSERT INTO pairing_audit(at,actor,action,subject) VALUES (?,?,?,?)').run(
          now,
          request.deviceId,
          'redeem',
          request.id,
        )
        return { deviceId: request.deviceId, token, endpoint }
      })
    })
  }
  list(actor: string) {
    return this.operation(({ db }) => {
      this.active({ db, device: actor })
      return {
        devices: db
          .prepare(
            'SELECT id,name,platform,created_at,last_seen_at,sponsor,revoked_at FROM pairing_devices ORDER BY created_at,id',
          )
          .all()
          .map((row) => ({
            id: String(row.id),
            name: String(row.name),
            platform: String(row.platform),
            createdAt: Number(row.created_at),
            lastSeenAt: Number(row.last_seen_at),
            sponsor: row.sponsor,
            revokedAt: row.revoked_at,
            current: row.id === actor,
          })),
      }
    })
  }
  revoke({
    actor,
    subject,
  }: {
    actor: string
    subject: string
  }): Effect.Effect<{ ok: true }, PairingError> {
    return this.operation(({ db, now }) => {
      this.active({ db, device: actor })
      db.prepare('UPDATE pairing_devices SET revoked_at=COALESCE(revoked_at,?) WHERE id=?').run(
        now,
        subject,
      )
      db.prepare(
        'UPDATE pairing_invitations SET receipt=NULL,expires_at=MIN(expires_at,?) WHERE sponsor=? OR redeemed_device=?',
      ).run(now, subject, subject)
      db.prepare('INSERT INTO pairing_audit(at,actor,action,subject) VALUES (?,?,?,?)').run(
        now,
        actor,
        'revoke',
        subject,
      )
      return { ok: true }
    })
  }
}
