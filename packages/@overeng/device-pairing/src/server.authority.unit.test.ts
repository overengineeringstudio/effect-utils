import { randomBytes } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'

import { expect, it } from '@effect/vitest'
import { Effect } from 'effect'

import { PairingService } from './server.ts'
import { sqlitePairingStore } from './sqlite.ts'

it.effect('issues bounded invitations and never resurrects a revoked migrated credential', () =>
  Effect.gen(function* () {
    const db = yield* Effect.acquireRelease(
      Effect.sync(() => new DatabaseSync(':memory:')),
      (value) => Effect.sync(() => value.close()),
    )
    const service = new PairingService({
      store: sqlitePairingStore(db),
      options: {
        app: 'example',
        endpoint: 'https://example.com',
        receiptKey: randomBytes(32),
        now: () => 1_000_000,
      },
    })
    yield* service.migrate({ owner: 'bootstrap-test-token' })
    expect(yield* service.authenticate({ device: 'owner', token: 'bootstrap-test-token' })).toBe(true)
    expect((yield* service.issue({ sponsor: 'owner' })).expiresAt).toBe(1_300_000)
    expect((yield* service.list('owner')).devices[0]?.current).toBe(true)
    yield* service.revoke({ actor: 'owner', subject: 'owner' })
    yield* service.migrate({ owner: 'bootstrap-test-token' })
    expect(yield* service.authenticate({ device: 'owner', token: 'bootstrap-test-token' })).toBe(false)
    expect((yield* Effect.flip(service.issue({ sponsor: 'owner' }))).code).toBe('unauthorized')
  }).pipe(Effect.scoped),
)
