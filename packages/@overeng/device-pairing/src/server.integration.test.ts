import { createHash, randomBytes, randomUUID } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'

import { describe, expect, it } from '@effect/vitest'
import { Effect, Schema } from 'effect'

import { PairingService } from './server.ts'
import { sqlitePairingStore } from './sqlite.ts'

const harness = Effect.gen(function* () {
  const db = yield* Effect.acquireRelease(
    Effect.sync(() => new DatabaseSync(':memory:')),
    (db) => Effect.sync(() => db.close()),
  )
  let now = 1_000_000
  const key = randomBytes(32)
  const store = sqlitePairingStore(db)
  const service = new PairingService({
    store,
    options: {
      app: 'test.app',
      endpoint: 'https://example.com',
      receiptKey: key,
      now: () => now,
    },
  })
  yield* service.migrate({ owner: 'bootstrap-test-token' })
  return {
    db,
    store,
    service,
    key,
    advance: (ms: number) => {
      now += ms
    },
    request: (invite: { id: string; code: string }) => ({
      id: invite.id,
      code: invite.code,
      requestId: randomBytes(32).toString('base64url'),
      deviceId: randomUUID(),
      name: 'New device',
    }),
  }
})
const irohEndpoint = (ticket: string) => {
  const publicKey = randomBytes(32)
  return {
    kind: 'iroh' as const,
    nodeId: publicKey.toString('hex'),
    fingerprint: `sha256:${createHash('sha256').update(publicKey).digest('base64url')}`,
    ticket,
    mediaUrl: 'https://example.com',
  }
}
describe('transactional pairing authority', () => {
  it.effect(
    'pairs, replays the identical receipt, lists and revokes from a newly paired device',
    () =>
      Effect.gen(function* () {
        const h = yield* harness
        const invite = yield* h.service.issue({ sponsor: 'owner' })
        const request = h.request(invite)
        const first = yield* h.service.redeem({ input: request })
        expect(yield* h.service.redeem({ input: request })).toEqual(first)
        expect(
          yield* h.service.authenticate({ device: request.deviceId, token: first.token }),
        ).toBe(true)
        expect((yield* h.service.list(request.deviceId)).devices).toHaveLength(2)
        yield* h.service.revoke({ actor: request.deviceId, subject: 'owner' })
        expect(
          yield* h.service.authenticate({ device: 'owner', token: 'bootstrap-test-token' }),
        ).toBe(false)
        expect(
          yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(
            h.db.prepare('SELECT * FROM pairing_devices').all(),
          ),
        ).not.toContain(first.token)
        expect(
          yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(
            h.db.prepare('SELECT * FROM pairing_invitations').all(),
          ),
        ).not.toContain(invite.code)
      }).pipe(Effect.scoped),
  )
  it.effect(
    'rejects expiry, altered retries, second devices and sponsored invitations after revocation',
    () =>
      Effect.gen(function* () {
        const h = yield* harness
        const expired = yield* h.service.issue({ sponsor: 'owner' })
        h.advance(300_000)
        expect((yield* Effect.result(h.service.redeem({ input: h.request(expired) })))._tag).toBe(
          'Failure',
        )
        const invite = yield* h.service.issue({ sponsor: 'owner' })
        const request = h.request(invite)
        yield* h.service.redeem({ input: request })
        expect(
          (yield* Effect.result(h.service.redeem({ input: { ...request, name: 'changed' } })))._tag,
        ).toBe('Failure')
        expect((yield* Effect.result(h.service.redeem({ input: h.request(invite) })))._tag).toBe(
          'Failure',
        )
        const sponsored = yield* h.service.issue({ sponsor: request.deviceId })
        yield* h.service.revoke({ actor: 'owner', subject: request.deviceId })
        expect((yield* Effect.result(h.service.redeem({ input: h.request(sponsored) })))._tag).toBe(
          'Failure',
        )
        expect((yield* Effect.result(h.service.redeem({ input: request })))._tag).toBe('Failure')
        const recovery = h.request(yield* h.service.issue({ sponsor: 'owner' }))
        yield* h.service.redeem({ input: { ...recovery, deviceId: request.deviceId } })
        expect((yield* Effect.result(h.service.redeem({ input: h.request(sponsored) })))._tag).toBe(
          'Failure',
        )
      }).pipe(Effect.scoped),
  )
  it.effect('migration never resurrects a revoked bootstrap token', () =>
    Effect.gen(function* () {
      const h = yield* harness
      yield* h.service.revoke({ actor: 'owner', subject: 'owner' })
      yield* h.service.migrate({ owner: 'bootstrap-test-token' })
      expect(
        yield* h.service.authenticate({ device: 'owner', token: 'bootstrap-test-token' }),
      ).toBe(false)
    }).pipe(Effect.scoped),
  )
  it.effect('fails safe on lost receipt key and purges expired encrypted receipts', () =>
    Effect.gen(function* () {
      const h = yield* harness
      const request = h.request(yield* h.service.issue({ sponsor: 'owner' }))
      const paired = yield* h.service.redeem({ input: request })
      const restored = new PairingService({
        store: h.store,
        options: {
          app: 'test.app',
          endpoint: 'https://example.com',
          receiptKey: randomBytes(32),
          now: () => 1_000_000,
        },
      })
      expect((yield* Effect.result(restored.redeem({ input: request })))._tag).toBe('Failure')
      expect(yield* restored.authenticate({ device: request.deviceId, token: paired.token })).toBe(
        true,
      )
      const recovery = {
        ...h.request(yield* restored.issue({ sponsor: 'owner' })),
        deviceId: request.deviceId,
      }
      const recovered = yield* restored.redeem({ input: recovery })
      expect(recovered.token).not.toEqual(paired.token)
      expect(yield* restored.authenticate({ device: request.deviceId, token: paired.token })).toBe(
        false,
      )
      expect(
        yield* restored.authenticate({ device: request.deviceId, token: recovered.token }),
      ).toBe(true)
      expect((yield* Effect.result(h.service.redeem({ input: request })))._tag).toBe('Failure')
      h.advance(600_000)
      yield* h.service.purge()
      expect((yield* Effect.result(h.service.redeem({ input: request })))._tag).toBe('Failure')
      expect(
        h.db.prepare('SELECT receipt FROM pairing_invitations WHERE id=?').get(recovery.id)
          ?.receipt ?? null,
      ).toBeNull()
    }).pipe(Effect.scoped),
  )
  it.effect('admits one winner when distinct devices redeem the same invitation', () =>
    Effect.gen(function* () {
      const h = yield* harness
      const invite = yield* h.service.issue({ sponsor: 'owner' })
      const results = yield* Effect.all(
        [
          Effect.result(h.service.redeem({ input: h.request(invite) })),
          Effect.result(h.service.redeem({ input: h.request(invite) })),
        ],
        { concurrency: 'unbounded' },
      )
      expect(results.filter((result) => result._tag === 'Success')).toHaveLength(1)
      expect(results.filter((result) => result._tag === 'Failure')).toHaveLength(1)
      expect((yield* h.service.list('owner')).devices).toHaveLength(2)
    }).pipe(Effect.scoped),
  )
  it.effect('bounds invitation issuance and rejects unknown fields and bad codes uniformly', () =>
    Effect.gen(function* () {
      const h = yield* harness
      const invite = yield* h.service.issue({ sponsor: 'owner' })
      expect(
        (yield* Effect.result(
          h.service.redeem({ input: { ...h.request(invite), surprise: true } }),
        ))._tag,
      ).toBe('Failure')
      expect(
        (yield* Effect.result(
          h.service.redeem({
            input: { ...h.request(invite), code: randomBytes(32).toString('base64url') },
          }),
        ))._tag,
      ).toBe('Failure')
      for (let index = 1; index < 20; index++) yield* h.service.issue({ sponsor: 'owner' })
      expect((yield* Effect.result(h.service.issue({ sponsor: 'owner' })))._tag).toBe('Failure')
    }).pipe(Effect.scoped),
  )
  it.effect(
    'binds invitations and replays to the issued carrier while ticket routing hints may rotate',
    () =>
      Effect.gen(function* () {
        const h = yield* harness
        const iroh = irohEndpoint('ticket-a')
        const invite = yield* h.service.issue({ sponsor: 'owner', endpoint: iroh })
        expect(invite.endpoints).toEqual([iroh])
        const request = h.request(invite)
        // An HTTPS carrier must never redeem an iroh-pinned invite (no cross-carrier downgrade).
        expect((yield* Effect.result(h.service.redeem({ input: request })))._tag).toBe('Failure')
        expect(
          (yield* Effect.result(
            h.service.redeem({
              input: request,
              expectedEndpoint: { ...iroh, nodeId: irohEndpoint('ticket-a').nodeId },
            }),
          ))._tag,
        ).toBe('Failure')
        expect(
          (yield* Effect.result(
            h.service.redeem({
              input: request,
              expectedEndpoint: { ...iroh, mediaUrl: 'https://other.example.com' },
            }),
          ))._tag,
        ).toBe('Failure')
        const first = yield* h.service.redeem({
          input: request,
          expectedEndpoint: { ...iroh, ticket: 'ticket-b' },
        })
        expect(first.endpoint).toEqual(iroh)
        expect(yield* h.service.redeem({ input: request, expectedEndpoint: iroh })).toEqual(first)
        expect((yield* Effect.result(h.service.redeem({ input: request })))._tag).toBe('Failure')
        // A device paired over iroh can still invite, list and revoke with HTTPS-issued invites unchanged.
        const https = yield* h.service.issue({ sponsor: request.deviceId })
        expect(https.endpoints).toEqual([{ kind: 'https', url: 'https://example.com' }])
        expect(
          (yield* Effect.result(
            h.service.redeem({ input: h.request(https), expectedEndpoint: iroh }),
          ))._tag,
        ).toBe('Failure')
        expect((yield* h.service.list(request.deviceId)).devices).toHaveLength(2)
        yield* h.service.revoke({ actor: request.deviceId, subject: request.deviceId })
        expect(
          yield* h.service.authenticate({ device: request.deviceId, token: first.token }),
        ).toBe(false)
      }).pipe(Effect.scoped),
  )
  it.effect(
    'migrates pre-endpoint invitations to the configured HTTPS authority without disturbing devices or receipts',
    () =>
      Effect.gen(function* () {
        const db = yield* Effect.acquireRelease(
          Effect.sync(() => new DatabaseSync(':memory:')),
          (value) => Effect.sync(() => value.close()),
        )
        db.exec(`CREATE TABLE pairing_devices (
      id TEXT PRIMARY KEY, name TEXT NOT NULL, platform TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
      created_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL, sponsor TEXT, revoked_at INTEGER);
      CREATE TABLE pairing_invitations (
      id TEXT PRIMARY KEY, code_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, sponsor TEXT NOT NULL,
      redeemed_device TEXT, request_hash TEXT, receipt TEXT, receipt_until INTEGER);`)
        const now = 1_000_000
        const code = randomBytes(32).toString('base64url')
        const id = randomUUID()
        db.prepare('INSERT INTO pairing_devices VALUES (?,?,?,?,?,?,NULL,NULL)').run(
          'owner',
          'owner',
          'migrated',
          createHash('sha256').update('bootstrap-test-token').digest('hex'),
          now,
          now,
        )
        db.prepare(
          'INSERT INTO pairing_invitations(id,code_hash,expires_at,sponsor) VALUES (?,?,?,?)',
        ).run(id, createHash('sha256').update(code).digest('hex'), now + 300_000, 'owner')
        const service = new PairingService({
          store: sqlitePairingStore(db),
          options: {
            app: 'test.app',
            endpoint: 'https://example.com',
            receiptKey: randomBytes(32),
            now: () => now,
          },
        })
        expect(
          yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(
            String(
              db.prepare('SELECT endpoint FROM pairing_invitations WHERE id=?').get(id)?.endpoint,
            ),
          ),
        ).toEqual({ kind: 'https', url: 'https://example.com' })
        expect(
          yield* service.authenticate({ device: 'owner', token: 'bootstrap-test-token' }),
        ).toBe(true)
        const request = {
          id,
          code,
          requestId: randomBytes(32).toString('base64url'),
          deviceId: randomUUID(),
          name: 'Legacy invite',
        }
        expect(
          (yield* Effect.result(
            service.redeem({ input: request, expectedEndpoint: irohEndpoint('ticket-a') }),
          ))._tag,
        ).toBe('Failure')
        const first = yield* service.redeem({ input: request })
        // Reopening is idempotent: the column exists and already-bound rows are untouched.
        const reopened = new PairingService({
          store: sqlitePairingStore(db),
          options: {
            app: 'test.app',
            endpoint: 'https://example.com',
            receiptKey: service.options.receiptKey,
            now: () => now,
          },
        })
        expect(yield* reopened.redeem({ input: request })).toEqual(first)
      }).pipe(Effect.scoped),
  )
})
