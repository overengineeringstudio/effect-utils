import { randomBytes, randomUUID } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'

import { describe, expect, it } from '@effect/vitest'
import { Effect } from 'effect'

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
})
