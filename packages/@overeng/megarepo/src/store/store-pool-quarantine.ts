import { Effect, Schema, Stream } from 'effect'
import * as ChildProcess from 'effect/process/ChildProcess'
import { ChildProcessSpawner } from 'effect/process/ChildProcessSpawner'

/** Every code path is pinned by its full Nix store path; state is a dedicated private directory. */
export const PoolQuarantineConfig = Schema.Struct({
  python: Schema.String,
  bridge: Schema.String,
  retirementModule: Schema.String,
  treeHelper: Schema.String,
  guardHelper: Schema.String,
  stateDir: Schema.String,
})
export type PoolQuarantineConfig = typeof PoolQuarantineConfig.Type

export class PoolQuarantineError extends Schema.TaggedError<PoolQuarantineError>()(
  'PoolQuarantineError',
  { message: Schema.String },
) {}

export const PoolQuarantineRoot = Schema.Struct({
  path: Schema.String,
  common: Schema.String,
  gitDir: Schema.String,
  branch: Schema.NullOr(Schema.String),
  head: Schema.String,
  expectedIdentity: Schema.Struct({ dev: Schema.String, ino: Schema.String }),
  selectedAt: Schema.Number,
})
export type PoolQuarantineRoot = typeof PoolQuarantineRoot.Type

export const PoolQuarantineClaim = Schema.Struct({
  batch: Schema.String,
  candidate: Schema.String,
  claimedAt: Schema.Number,
  dueAt: Schema.Number,
  custodyPath: Schema.String,
})
export type PoolQuarantineClaim = typeof PoolQuarantineClaim.Type

export const PoolQuarantineActivity = Schema.Struct({
  candidate: Schema.String,
  action: Schema.Literals([
    'ready',
    'waiting',
    'restored',
    'held',
    'busy',
    'none',
    'aborted',
    'claimed',
  ]),
  reason: Schema.optional(Schema.String),
  dueAt: Schema.optional(Schema.Number),
})
export const PoolQuarantineInspection = Schema.Struct({
  candidates: Schema.Array(
    Schema.Struct({
      batch: Schema.String,
      candidate: Schema.String,
      path: Schema.String,
      state: Schema.String,
      claimedAt: Schema.optional(Schema.Number),
      dueAt: Schema.optional(Schema.Number),
      custodyPath: Schema.optional(Schema.String),
    }),
  ),
  activity: Schema.Array(PoolQuarantineActivity),
})
export type PoolQuarantineInspection = typeof PoolQuarantineInspection.Type
export const PoolQuarantineResult = Schema.Struct({ results: Schema.Array(PoolQuarantineActivity) })
export type PoolQuarantineResult = typeof PoolQuarantineResult.Type

const Request = Schema.Union([
  Schema.Struct({ operation: Schema.Literal('quarantine'), root: PoolQuarantineRoot }),
  Schema.Struct({ operation: Schema.Literal('inspect'), target: Schema.optional(Schema.String) }),
  Schema.Struct({ operation: Schema.Literals(['restore', 'reclaim']), target: Schema.String }),
])
const Envelope = Schema.Union([
  Schema.Struct({ version: Schema.Literal(1), ok: Schema.Literal(true), result: Schema.Unknown }),
  Schema.Struct({
    version: Schema.Literal(1),
    ok: Schema.Literal(false),
    reason: Schema.String,
    detail: Schema.String,
  }),
])
const immutable = /^\/nix\/store\/[0-9abcdfghijklmnpqrsvwxyz]{32}-[^/]+(?:\/[^/]+)*$/u
const canonical = (path: string) =>
  path.startsWith('/') &&
  path !== '/' &&
  !path.includes('\0') &&
  path
    .slice(1)
    .split('/')
    .every((part) => part !== '' && part !== '.' && part !== '..')
const failure = (cause?: unknown) =>
  cause instanceof PoolQuarantineError
    ? cause
    : new PoolQuarantineError({ message: 'Shared pool quarantine operation failed; HOLD' })

/** Configuration validation does not start a subprocess or scan holders. */
export const validatePoolQuarantineConfig = (config: PoolQuarantineConfig) =>
  Effect.gen(function* () {
    const pinned = [
      config.python,
      config.bridge,
      config.retirementModule,
      config.treeHelper,
      config.guardHelper,
    ]
    if (
      pinned.some((path) => !canonical(path) || !immutable.test(path)) ||
      !canonical(config.stateDir)
    )
      return yield* failure()
  })

const invoke = Effect.fn('PoolQuarantine.invoke')(function* (
  config: PoolQuarantineConfig,
  request: typeof Request.Type,
) {
  yield* validatePoolQuarantineConfig(config)
  const input = new TextEncoder().encode(
    yield* Schema.encodeEffect(Schema.fromJsonString(Request))(request),
  )
  if (input.length > 1024 * 1024) return yield* failure()
  const response = yield* Effect.scoped(
    Effect.gen(function* () {
      const spawner = yield* ChildProcessSpawner
      const child = yield* spawner.spawn(
        ChildProcess.make(
          config.python,
          [
            '-I',
            '-B',
            config.bridge,
            '--retirement-module',
            config.retirementModule,
            '--tree-helper',
            config.treeHelper,
            '--guard-helper',
            config.guardHelper,
            '--state-dir',
            config.stateDir,
          ],
          {
            cwd: '/',
            stdin: Stream.succeed(input),
            stdout: 'pipe',
            stderr: 'ignore',
            forceKillAfter: '1 second',
          },
        ),
      )
      const parts: Uint8Array[] = []
      let size = 0
      const [, code] = yield* Effect.all(
        [
          Stream.runForEach(child.stdout, (part) => {
            size += part.length
            if (size > 16 * 1024 * 1024) return Effect.fail(failure())
            parts.push(part)
            return Effect.void
          }),
          child.exitCode,
        ],
        { concurrency: 2 },
      )
      const bytes = new Uint8Array(size)
      let offset = 0
      for (const part of parts) {
        bytes.set(part, offset)
        offset += part.length
      }
      const text = yield* Effect.try({
        try: () => new TextDecoder('utf-8', { fatal: true }).decode(bytes),
        catch: failure,
      })
      const envelope = yield* Schema.decodeEffect(Schema.fromJsonString(Envelope))(text)
      if (!envelope.ok)
        return yield* new PoolQuarantineError({ message: `${envelope.reason}: ${envelope.detail}` })
      if (code !== 0) return yield* failure()
      return envelope.result
    }),
  )
  return response
})

/** Caller holds its root lock and owns clean/fixed-HEAD/selection proof. Seconds are Unix wall time. */
export const quarantinePoolRoot = (
  config: PoolQuarantineConfig,
  root: PoolQuarantineRoot,
): Effect.Effect<PoolQuarantineClaim, PoolQuarantineError, ChildProcessSpawner> =>
  invoke(config, { operation: 'quarantine', root }).pipe(
    Effect.flatMap(Schema.decodeEffect(PoolQuarantineClaim)),
    Effect.mapError(failure),
  )

/** Fresh shared same-UID advisory holder/activity scan; positive activity automatically restores. */
export const inspectPoolQuarantine = (
  config: PoolQuarantineConfig,
  target?: string,
): Effect.Effect<PoolQuarantineInspection, PoolQuarantineError, ChildProcessSpawner> =>
  invoke(config, { operation: 'inspect', ...(target === undefined ? {} : { target }) }).pipe(
    Effect.flatMap(Schema.decodeEffect(PoolQuarantineInspection)),
    Effect.mapError(failure),
  )

/** Restore uses shared NOREPLACE and unlocks only the Git lock owned by this candidate. */
export const restorePoolQuarantine = (
  config: PoolQuarantineConfig,
  target: string,
): Effect.Effect<PoolQuarantineResult, PoolQuarantineError, ChildProcessSpawner> =>
  invoke(config, { operation: 'restore', target }).pipe(
    Effect.flatMap(Schema.decodeEffect(PoolQuarantineResult)),
    Effect.mapError(failure),
  )

/** Only freshly rechecked, unchanged roots mature for a genuine 24h are reclaimed by restore, NEVER delete. */
export const reclaimPoolQuarantine = (
  config: PoolQuarantineConfig,
  target: string,
): Effect.Effect<PoolQuarantineResult, PoolQuarantineError, ChildProcessSpawner> =>
  invoke(config, { operation: 'reclaim', target }).pipe(
    Effect.flatMap(Schema.decodeEffect(PoolQuarantineResult)),
    Effect.mapError(failure),
  )
