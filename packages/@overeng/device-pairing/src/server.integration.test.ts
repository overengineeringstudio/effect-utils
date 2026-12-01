import { randomBytes, randomUUID } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { describe, expect, it } from '@effect/vitest'
import { Effect } from 'effect'
import { PairingService } from './server.ts'
import { sqlitePairingStore } from './sqlite.ts'

const harness = Effect.gen(function* () {
  const db = yield* Effect.acquireRelease(Effect.sync(() => new DatabaseSync(':memory:')), (db) => Effect.sync(() => db.close()))
  let now = 1_000_000
  const key = randomBytes(32)
  const store = sqlitePairingStore(db)
  const service = new PairingService(store, { app: 'test.app', endpoint: 'https://example.com', receiptKey: key, now: () => now })
  yield* service.migrate({ owner: 'bootstrap-test-token' })
  return { db, store, service, key, advance: (ms: number) => { now += ms }, request: (invite: { id: string; code: string }) => ({ id: invite.id, code: invite.code, requestId: randomBytes(32).toString('base64url'), deviceId: randomUUID(), name: 'New device' }) }
})
describe('transactional pairing authority', () => {
  it.effect('pairs, replays the identical receipt, lists and revokes from a newly paired device', () => Effect.gen(function* () {
    const h = yield* harness
    const invite = yield* h.service.issue('owner')
    const request = h.request(invite)
    const first = yield* h.service.redeem(request)
    expect(yield* h.service.redeem(request)).toEqual(first)
    expect(yield* h.service.authenticate(request.deviceId, first.token)).toBe(true)
    expect((yield* h.service.list(request.deviceId)).devices).toHaveLength(2)
    yield* h.service.revoke(request.deviceId, 'owner')
    expect(yield* h.service.authenticate('owner', 'bootstrap-test-token')).toBe(false)
    expect(JSON.stringify(h.db.prepare('SELECT * FROM pairing_devices').all())).not.toContain(first.token)
    expect(JSON.stringify(h.db.prepare('SELECT * FROM pairing_invitations').all())).not.toContain(invite.code)
  }).pipe(Effect.scoped))
  it.effect('rejects expiry, altered retries, second devices and sponsored invitations after revocation', () => Effect.gen(function* () {
    const h = yield* harness
    const expired = yield* h.service.issue('owner')
    h.advance(300_000)
    expect((yield* Effect.result(h.service.redeem(h.request(expired))))._tag).toBe('Failure')
    const invite = yield* h.service.issue('owner')
    const request = h.request(invite)
    yield* h.service.redeem(request)
    expect((yield* Effect.result(h.service.redeem({ ...request, name: 'changed' })))._tag).toBe('Failure')
    expect((yield* Effect.result(h.service.redeem(h.request(invite))))._tag).toBe('Failure')
    const sponsored = yield* h.service.issue(request.deviceId)
    yield* h.service.revoke('owner', request.deviceId)
    expect((yield* Effect.result(h.service.redeem(h.request(sponsored))))._tag).toBe('Failure')
    expect((yield* Effect.result(h.service.redeem(request)))._tag).toBe('Failure')
    const recovery = h.request(yield* h.service.issue('owner'))
    yield* h.service.redeem({ ...recovery, deviceId: request.deviceId })
    expect((yield* Effect.result(h.service.redeem(h.request(sponsored))))._tag).toBe('Failure')
  }).pipe(Effect.scoped))
  it.effect('migration never resurrects a revoked bootstrap token', () => Effect.gen(function* () {
    const h = yield* harness
    yield* h.service.revoke('owner', 'owner')
    yield* h.service.migrate({ owner: 'bootstrap-test-token' })
    expect(yield* h.service.authenticate('owner', 'bootstrap-test-token')).toBe(false)
  }).pipe(Effect.scoped))
  it.effect('fails safe on lost receipt key and purges expired encrypted receipts', () => Effect.gen(function* () {
    const h = yield* harness
    const request = h.request(yield* h.service.issue('owner'))
    const paired = yield* h.service.redeem(request)
    const restored = new PairingService(h.store, { app: 'test.app', endpoint: 'https://example.com', receiptKey: randomBytes(32), now: () => 1_000_000 })
    expect((yield* Effect.result(restored.redeem(request)))._tag).toBe('Failure')
    expect(yield* restored.authenticate(request.deviceId, paired.token)).toBe(true)
    const recovery = { ...h.request(yield* restored.issue('owner')), deviceId: request.deviceId }
    const recovered = yield* restored.redeem(recovery)
    expect(recovered.token).not.toEqual(paired.token)
    expect(yield* restored.authenticate(request.deviceId, paired.token)).toBe(false)
    expect(yield* restored.authenticate(request.deviceId, recovered.token)).toBe(true)
    expect((yield* Effect.result(h.service.redeem(request)))._tag).toBe('Failure')
    h.advance(600_000)
    yield* h.service.purge()
    expect((yield* Effect.result(h.service.redeem(request)))._tag).toBe('Failure')
    expect(h.db.prepare('SELECT receipt FROM pairing_invitations WHERE id=?').get(recovery.id)?.receipt ?? null).toBeNull()
  }).pipe(Effect.scoped))
  it.effect('admits one winner when distinct devices redeem the same invitation', () => Effect.gen(function* () {
    const h = yield* harness
    const invite = yield* h.service.issue('owner')
    const results = yield* Effect.all([Effect.result(h.service.redeem(h.request(invite))), Effect.result(h.service.redeem(h.request(invite)))], { concurrency: 'unbounded' })
    expect(results.filter((result) => result._tag === 'Success')).toHaveLength(1)
    expect(results.filter((result) => result._tag === 'Failure')).toHaveLength(1)
    expect((yield* h.service.list('owner')).devices).toHaveLength(2)
  }).pipe(Effect.scoped))
  it.effect('bounds invitation issuance and rejects unknown fields and bad codes uniformly', () => Effect.gen(function* () {
    const h = yield* harness
    const invite = yield* h.service.issue('owner')
    expect((yield* Effect.result(h.service.redeem({ ...h.request(invite), surprise: true })))._tag).toBe('Failure')
    expect((yield* Effect.result(h.service.redeem({ ...h.request(invite), code: randomBytes(32).toString('base64url') })))._tag).toBe('Failure')
    for (let index = 1; index < 20; index++) yield* h.service.issue('owner')
    expect((yield* Effect.result(h.service.issue('owner')))._tag).toBe('Failure')
  }).pipe(Effect.scoped))
})
