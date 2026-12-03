import { randomUUID } from 'node:crypto'
import { open, rename } from 'node:fs/promises'
import { dirname, isAbsolute, join, resolve } from 'node:path'

import { Effect, Exit, Option, Schema, Semaphore } from 'effect'
import * as FileSystem from 'effect/FileSystem'

import { EffectPath } from '@overeng/effect-path'

import { withPoolRootActionLock } from './git-writer-lock.ts'
import { createStoreWorktree } from './store-deletion-lease.ts'
import { runPoolCommand } from './store-pool-install.ts'
import {
  protectPlainPoolRoot,
  requirePlainPoolCustody,
  transferPlainPoolCustody,
} from './store-pool-plain-custody.ts'
import { inspectPlainPoolSource, requirePlainPoolCheckout } from './store-pool-plain-source.ts'
import {
  PoolQuarantineConfig,
  quarantinePoolRoot,
  inspectPoolQuarantine,
  reclaimPoolQuarantine,
  validatePoolQuarantineConfig,
} from './store-pool-quarantine.ts'
import { PoolError } from './store-pool-state.ts'

const Positive = Schema.Number.check(Schema.makeFilter((n) => Number.isSafeInteger(n) && n > 0))
export const PlainPoolConfig = Schema.Struct({
  mode: Schema.Literal('plain'),
  base: Schema.NonEmptyString,
  bare: Schema.NonEmptyString,
  repo: Schema.NonEmptyString,
  commit: Schema.String.check(Schema.isPattern(/^[a-f0-9]{40}$/u)),
  stateDir: Schema.NonEmptyString,
  serviceUnit: Schema.NonEmptyString,
  maxSlots: Positive,
  maxBytes: Positive,
  maxSlotBytes: Positive,
  freeFloorBytes: Positive,
  quarantine: PoolQuarantineConfig,
})
export type PlainPoolConfig = typeof PlainPoolConfig.Type
export const PlainPoolRequest = Schema.Union([
  Schema.Struct({ operation: Schema.Literal('allocate') }),
  Schema.Struct({ operation: Schema.Literal('claim'), id: Schema.NonEmptyString }),
  Schema.Struct({
    operation: Schema.Literal('release'),
    id: Schema.NonEmptyString,
    token: Schema.NonEmptyString,
  }),
  Schema.Struct({ operation: Schema.Literal('refresh') }),
  Schema.Struct({ operation: Schema.Literal('status') }),
])
export type PlainPoolRequest = typeof PlainPoolRequest.Type
const Slot = Schema.Struct({
  id: Schema.String,
  path: Schema.String,
  branch: Schema.String,
  state: Schema.Literals(['allocating', 'ready', 'claimed', 'quarantining', 'quarantined', 'held']),
  token: Schema.String,
  dev: Schema.String,
  ino: Schema.String,
  admin: Schema.String,
  adminDev: Schema.String,
  adminIno: Schema.String,
  historyDigest: Schema.String,
  historyBytes: Schema.Number,
  bytes: Schema.Number,
  rootBytes: Schema.Number,
  adminBytes: Schema.Number,
  generation: Schema.Number,
  candidate: Schema.String,
  batch: Schema.String,
  dueAt: Schema.Number,
  reason: Schema.String,
})
type Slot = typeof Slot.Type
const Ledger = Schema.Struct({
  version: Schema.Literal(1),
  mode: Schema.Literal('plain-no-delete'),
  bare: Schema.String,
  commit: Schema.String,
  reservationBytes: Schema.Number,
  quarantineStateDir: Schema.String,
  slots: Schema.Array(Slot),
})
const decodeLedger = Schema.decodeEffect(Schema.fromJsonString(Ledger), {
  onExcessProperty: 'error',
})
const encodeLedger = Schema.encodeSync(Schema.fromJsonString(Ledger))
const fail = (message: string) => new PoolError({ message })
const visible = ({ token: _token, ...slot }: Slot) => slot

/** New authoritative namespace: never converts or discards the native pool ledger.
 * Every interrupted allocation remains charged; this service has no remove operation.
 */
export const makePlainPoolController = (config: PlainPoolConfig) =>
  Effect.gen(function* () {
    yield* validatePoolQuarantineConfig(config.quarantine)
    const fs = yield* FileSystem.FileSystem
    for (const path of [config.base, config.bare, config.stateDir]) {
      if (!isAbsolute(path) || resolve(path) !== path || (yield* fs.realPath(path)) !== path)
        return yield* fail('Canonical existing pool directories required')
    }
    const stateInfo = yield* fs.lstat(config.stateDir)
    if (
      stateInfo.type !== 'Directory' ||
      (stateInfo.mode & 0o077) !== 0 ||
      process.getuid === undefined ||
      Option.getOrUndefined(stateInfo.uid) !== process.getuid()
    )
      return yield* fail('Plain pool state must be private and owned by the serving UID')
    if (
      !Number.isSafeInteger(config.maxSlots * config.maxSlotBytes) ||
      config.quarantine.stateDir !== join(config.stateDir, 'retirement') ||
      config.stateDir === config.base ||
      config.stateDir.startsWith(`${config.base}/`) ||
      config.base.startsWith(`${config.stateDir}/`) ||
      !/^[A-Za-z0-9][A-Za-z0-9._-]*\/[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(config.repo) ||
      config.maxSlotBytes > config.maxBytes ||
      config.maxSlots * config.maxSlotBytes > config.maxBytes ||
      join(config.base, 'github.com', config.repo, '.bare') !== config.bare
    )
      return yield* fail('Inconsistent plain pool repository or capacity bounds')
    yield* requirePlainPoolCheckout({ path: config.bare })
    const ledgerPath = join(config.stateDir, 'plain-state-v1.json')
    const initializedPath = join(config.stateDir, 'plain-initialized-v1')
    const gate = yield* Semaphore.make(1)
    const persist = (slots: ReadonlyArray<Slot>) =>
      Effect.tryPromise(async () => {
        const temporary = `${ledgerPath}.${randomUUID()}`
        const file = await open(temporary, 'wx', 0o600)
        try {
          await file.writeFile(
            encodeLedger({
              version: 1,
              mode: 'plain-no-delete',
              bare: config.bare,
              commit: config.commit,
              reservationBytes: config.maxSlotBytes,
              quarantineStateDir: config.quarantine.stateDir,
              slots,
            }),
          )
          await file.sync()
        } finally {
          await file.close()
        }
        await rename(temporary, ledgerPath)
        const directory = await open(config.stateDir, 'r')
        try {
          await directory.sync()
        } finally {
          await directory.close()
        }
      }).pipe(
        Effect.mapError((cause) => fail(`Plain pool persistence failed: ${cause}`)),
        Effect.uninterruptible,
      )
    const initialize = Effect.tryPromise(async () => {
      const file = await open(initializedPath, 'wx', 0o600)
      try {
        await file.writeFile('plain-no-delete-v1\n')
        await file.sync()
      } finally {
        await file.close()
      }
      const directory = await open(config.stateDir, 'r')
      try {
        await directory.sync()
      } finally {
        await directory.close()
      }
    }).pipe(
      Effect.mapError((cause) => fail(`Plain pool initialization failed: ${cause}`)),
      Effect.uninterruptible,
    )
    const source = (slot: Slot, { requireBarrier = true }: { requireBarrier?: boolean } = {}) =>
      Effect.gen(function* () {
        if (
          !/^[a-f0-9-]{36}$/u.test(slot.id) ||
          slot.branch !== `mr-pool/plain/${slot.id}` ||
          slot.path !== join(dirname(config.bare), 'refs', 'heads', slot.branch)
        )
          return yield* fail('Plain slot path is outside its dedicated allocation namespace')
        const result = yield* inspectPlainPoolSource({
          path: slot.path,
          bare: config.bare,
          branch: slot.branch,
          commit: config.commit,
        })
        if (
          slot.dev !== '' &&
          (slot.dev !== result.dev ||
            slot.ino !== result.ino ||
            slot.admin !== result.admin ||
            slot.adminDev !== result.adminDev ||
            slot.adminIno !== result.adminIno ||
            slot.historyDigest !== result.historyDigest ||
            slot.historyBytes !== result.historyBytes)
        )
          return yield* fail('Plain pool root/admin identity or raw HEAD history changed')
        if (requireBarrier)
          yield* requirePlainPoolCustody({ ...slot, ...result, bare: config.bare })
        if (result.bytes > config.maxSlotBytes)
          return yield* fail('Plain slot exceeds its reservation; retained')
        return result
      })
    const retainRestoredBarrier = (slot: Slot) =>
      withPoolRootActionLock(slot.path)(
        Effect.gen(function* () {
          if (slot.dev !== '' && (yield* fs.exists(slot.path)))
            yield* protectPlainPoolRoot({ ...slot, bare: config.bare })
        }),
      ).pipe(Effect.catch((cause) => Effect.logError(cause)))
    const execute = (request: PlainPoolRequest) =>
      gate.withPermit(
        withPoolRootActionLock(config.stateDir)(
          Effect.gen(function* () {
            const started = performance.now()
            const exists = yield* fs.exists(ledgerPath)
            const initialized = yield* fs.exists(initializedPath)
            const orphanedState =
              !initialized &&
              ((yield* fs.exists(join(config.quarantine.stateDir, 'batches'))) ||
                (yield* runPoolCommand({
                  cwd: config.bare,
                  command: 'git',
                  args: ['for-each-ref', '--format=%(refname)', 'refs/heads/mr-pool/plain/'],
                })) !== '')
            if (!exists) {
              if (initialized || orphanedState)
                return yield* fail(
                  'Authoritative ledger missing after initialization or existing pool state; do not reset reservations',
                )
              yield* persist([])
            }
            const ledger = yield* decodeLedger(yield* fs.readFileString(ledgerPath))
            if (
              ledger.bare !== config.bare ||
              ledger.commit !== config.commit ||
              ledger.reservationBytes !== config.maxSlotBytes ||
              ledger.quarantineStateDir !== config.quarantine.stateDir
            )
              return yield* fail(
                'Authoritative plain ledger belongs to another configuration; do not overwrite',
              )
            if (!initialized) {
              if (ledger.slots.length !== 0 || orphanedState)
                return yield* fail(
                  'Authoritative ledger lacks initialization marker; do not silently adopt state',
                )
              // Only finalize an empty first initialization; never reset a lost ledger.
              yield* initialize
            }
            let slots: ReadonlyArray<Slot> = ledger.slots
            if (
              new Set(slots.map((slot) => slot.id)).size !== slots.length ||
              slots.some(
                (slot) =>
                  !/^[a-f0-9-]{36}$/u.test(slot.id) ||
                  slot.branch !== `mr-pool/plain/${slot.id}` ||
                  slot.path !== join(dirname(config.bare), 'refs', 'heads', slot.branch),
              )
            )
              return yield* fail('Plain ledger allocation namespace or uniqueness violated')
            const save = (next: Slot) =>
              Effect.gen(function* () {
                const updated = slots.some((slot) => slot.id === next.id)
                  ? slots.map((slot) => (slot.id === next.id ? next : slot))
                  : [...slots, next]
                yield* persist(updated)
                slots = updated
              })
            if (request.operation === 'status')
              return {
                deletionDisabled: true,
                slots: slots.map(visible),
                reservedBytes: slots.length * config.maxSlotBytes,
              }
            if (request.operation === 'refresh') {
              const observations = yield* inspectPoolQuarantine(config.quarantine)
              for (const slot of slots) {
                if (slot.state === 'quarantining' || slot.state === 'held') {
                  // A lost bridge response never disables the shared activity sweep.
                  // Interrupted returns remain charged and are never adopted as ready.
                  yield* retainRestoredBarrier(slot)
                  if (slot.state === 'quarantining')
                    yield* save({
                      ...slot,
                      state: 'held',
                      reason: 'Interrupted return; shared recovery remains active',
                    })
                  continue
                }
                if (slot.state !== 'quarantined') continue
                const observed = observations.candidates.find(
                  (candidate) =>
                    candidate.candidate === slot.candidate && candidate.path === slot.path,
                )
                const activityRestored = observations.activity.some(
                  (row) => row.candidate === slot.candidate && row.action === 'restored',
                )
                if (activityRestored || observed?.state === 'restored') {
                  yield* retainRestoredBarrier(slot)
                  yield* save({
                    ...slot,
                    state: 'held',
                    reason: 'Shared lifecycle restored on activity; not automatically reissued',
                  })
                  continue
                }
                if (observed === undefined || observed.state !== 'claimed') {
                  yield* retainRestoredBarrier(slot)
                  yield* save({
                    ...slot,
                    state: 'held',
                    reason: 'Shared candidate absent or not claimed; no automatic adoption',
                  })
                  continue
                }
                if (
                  observations.activity.some(
                    (row) => row.candidate === slot.candidate && row.action === 'ready',
                  )
                ) {
                  // Shared primitive repeats the nonremoving eligibility observation and
                  // restores using NOREPLACE. Wall-clock dueAt alone never authorizes reuse.
                  const reclaimed = yield* reclaimPoolQuarantine(config.quarantine, slot.candidate)
                  if (
                    !reclaimed.results.some(
                      (row) =>
                        row.candidate === slot.candidate &&
                        row.action === 'restored' &&
                        row.reason === 'explicit-restore',
                    )
                  ) {
                    yield* retainRestoredBarrier(slot)
                    yield* save({
                      ...slot,
                      state: 'held',
                      reason: 'Shared lifecycle did not authorize unchanged reuse',
                    })
                    continue
                  }
                  const checked = yield* withPoolRootActionLock(slot.path)(
                    Effect.gen(function* () {
                      const restored = yield* source(slot, { requireBarrier: false })
                      yield* protectPlainPoolRoot({ ...slot, ...restored, bare: config.bare })
                      return yield* source(slot)
                    }),
                  ).pipe(Effect.exit)
                  if (Exit.isFailure(checked)) {
                    yield* retainRestoredBarrier(slot)
                    yield* save({
                      ...slot,
                      state: 'held',
                      reason: 'Restored source changed; retained without reset',
                    })
                  } else {
                    yield* save({
                      ...slot,
                      ...checked.value,
                      state: 'ready',
                      token: '',
                      candidate: '',
                      batch: '',
                      dueAt: 0,
                      reason: '',
                      generation: slot.generation + 1,
                    })
                  }
                }
              }
              return {
                deletionDisabled: true,
                slots: slots.map(visible),
                activity: observations.activity,
              }
            }
            if (request.operation === 'allocate') {
              const { hooksPath } = yield* requirePlainPoolCheckout({ path: config.bare })
              if (
                slots.length >= config.maxSlots ||
                (slots.length + 1) * config.maxSlotBytes > config.maxBytes
              )
                return yield* fail(
                  'Plain pool slot or byte budget exhausted; no automatic deletion',
                )
              const available = Number(
                (yield* runPoolCommand({
                  cwd: config.base,
                  command: 'df',
                  args: ['--output=avail', '-B1', '--', config.base],
                }))
                  .split('\n')
                  .at(-1)
                  ?.trim(),
              )
              if (
                !Number.isSafeInteger(available) ||
                available - config.maxSlotBytes < config.freeFloorBytes
              )
                return yield* fail('Plain pool free-space floor would be crossed')
              const id = randomUUID()
              const branch = `mr-pool/plain/${id}`
              const slot: Slot = {
                id,
                branch,
                path: join(dirname(config.bare), 'refs', 'heads', branch),
                state: 'allocating',
                token: '',
                dev: '',
                ino: '',
                admin: '',
                adminDev: '',
                adminIno: '',
                historyDigest: '',
                historyBytes: 0,
                bytes: 0,
                rootBytes: 0,
                adminBytes: 0,
                generation: 1,
                candidate: '',
                batch: '',
                dueAt: 0,
                reason: '',
              }
              // Charge before the real Git writer runs. Failure leaves this exact root
              // retained and its reservation charged, including partial creation.
              yield* save(slot)
              return yield* Effect.gen(function* () {
                yield* runPoolCommand({
                  cwd: config.bare,
                  command: 'git',
                  args: ['cat-file', '-e', `${config.commit}^{commit}`],
                  env: { GIT_NO_LAZY_FETCH: '1', GIT_NO_REPLACE_OBJECTS: '1' },
                })
                yield* createStoreWorktree({
                  storeBasePath: EffectPath.unsafe.absoluteDir(`${config.base}/`),
                  repoPath: config.bare,
                  worktreePath: slot.path,
                  branch,
                  createBranch: true,
                  startPoint: config.commit,
                  lockReason: `mr-pool-plain:${id}`,
                  noCheckout: true,
                  expectedHooksPath: hooksPath,
                  env: { GIT_NO_LAZY_FETCH: '1', GIT_NO_REPLACE_OBJECTS: '1' },
                })
                const checked = yield* withPoolRootActionLock(slot.path)(
                  Effect.gen(function* () {
                    yield* runPoolCommand({
                      cwd: config.bare,
                      command: config.quarantine.python,
                      args: [
                        '-I',
                        '-B',
                        join(dirname(config.quarantine.bridge), 'mr-pool-plain-materialize.py'),
                        '--root',
                        slot.path,
                        '--bare',
                        config.bare,
                        '--commit',
                        config.commit,
                        '--hooks-path',
                        hooksPath,
                        '--max-bytes',
                        String(config.maxSlotBytes),
                      ],
                      env: { GIT_NO_LAZY_FETCH: '1', GIT_NO_REPLACE_OBJECTS: '1' },
                    })
                    const created = yield* source(slot, { requireBarrier: false })
                    yield* protectPlainPoolRoot({ ...slot, ...created, bare: config.bare })
                    return yield* source(slot)
                  }),
                )
                const ready = { ...slot, ...checked, state: 'ready' as const }
                yield* save(ready)
                return {
                  ...visible(ready),
                  allocationToUsableMs: performance.now() - started,
                  deletionDisabled: true,
                }
              }).pipe(
                Effect.tapError(() =>
                  save({
                    ...slot,
                    state: 'held',
                    reason: 'Allocation incomplete; capacity and any root retained',
                  }),
                ),
              )
            }
            const slot = slots.find((value) => value.id === request.id)
            if (slot === undefined) return yield* fail('Unknown plain slot')
            if (request.operation === 'claim')
              return yield* withPoolRootActionLock(slot.path)(
                Effect.gen(function* () {
                  if (slot.state !== 'ready') return yield* fail('Plain slot is not ready')
                  const checked = yield* source(slot).pipe(
                    Effect.tapError(() =>
                      save({
                        ...slot,
                        state: 'held',
                        reason: 'Ready slot changed; retained without reset',
                      }),
                    ),
                  )
                  const claimed = {
                    ...slot,
                    ...checked,
                    state: 'claimed' as const,
                    token: randomUUID(),
                  }
                  yield* save(claimed)
                  return {
                    ...visible(claimed),
                    token: claimed.token,
                    claimToUsableMs: performance.now() - started,
                    deletionDisabled: true,
                  }
                }),
              )
            if (slot.state !== 'claimed' || slot.token !== request.token)
              return yield* fail('Plain claim token or state mismatch')
            return yield* withPoolRootActionLock(slot.path)(
              Effect.gen(function* () {
                const selectedAt = Date.now() / 1000
                const checked = yield* source(slot)
                yield* save({ ...slot, state: 'quarantining' })
                const retired = yield* transferPlainPoolCustody(
                  { ...slot, ...checked, bare: config.bare },
                  quarantinePoolRoot(config.quarantine, {
                    path: slot.path,
                    common: config.bare,
                    gitDir: slot.admin,
                    branch: slot.branch,
                    head: config.commit,
                    expectedIdentity: { dev: checked.dev, ino: checked.ino },
                    selectedAt,
                  }),
                )
                const quarantined = {
                  ...slot,
                  ...checked,
                  state: 'quarantined' as const,
                  token: '',
                  candidate: retired.candidate,
                  batch: retired.batch,
                  dueAt: retired.dueAt,
                }
                yield* save(quarantined)
                return { ...visible(quarantined), deletionDisabled: true }
              }).pipe(
                Effect.tapError(() =>
                  save({
                    ...slot,
                    state: 'held',
                    reason: 'Return is non-plain or quarantine incomplete; no reset/deletion',
                  }),
                ),
                Effect.uninterruptible,
              ),
            )
          }),
        ),
      )
    return { execute }
  })
