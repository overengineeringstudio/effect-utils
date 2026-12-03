import { Effect, Schema } from 'effect'

/**
 * Test-only conformance probes. Every stack's reference Inbox exposes the same contract so the
 * portable suite can drive keyed lifecycle and error-normalization scenarios over JSON-RPC,
 * synchronizing only on gates it releases explicitly, never on elapsed time.
 */

/** Failure flavour: a tag outside the declared errors, or a declared tag with non-decoding data. */
export const ProbeMode = Schema.Struct({ mode: Schema.Literals(['undeclared', 'invalid-data']) })
/** Messages carried by the probe failures; the wire error is exactly `{ tag: 'TaskFailed', message }`. */
export const probeFailureMessage = {
  undeclared: 'Probe undeclared failure',
  'invalid-data': 'Probe invalid data',
} as const
/** Raw failure for a mode; neither value decodes against the Inbox's declared remote errors. */
export const probeFailure = ({ mode }: typeof ProbeMode.Type) =>
  mode === 'undeclared'
    ? { _tag: 'ProbeUndeclared', message: probeFailureMessage.undeclared }
    : { _tag: 'RemoteRejected', message: probeFailureMessage['invalid-data'], id: 404 }

/** Keyed optimistic save; `refetch` selects server persistence plus a deferred child refetch. */
export const ProbeSave = Schema.Struct({
  key: Schema.String,
  value: Schema.String,
  refetch: Schema.Boolean,
})
/**
 * Outcome for the `call`-th (1-based, in start order) gated network call on one channel and key.
 * Releasing before the call starts is allowed; a call whose caller was abandoned still consumes
 * its own number, so numbering never depends on cancellation.
 */
export const ProbeRelease = Schema.Struct({
  channel: Schema.Literals(['save', 'fetch']),
  key: Schema.String,
  call: Schema.Int.check(Schema.isGreaterThan(0)),
  ok: Schema.Boolean,
})
/** Input of the terminal-task barrier: a positive TaskRef id. */
export const ProbeTaskId = Schema.Struct({ taskId: Schema.Int.check(Schema.isGreaterThan(0)) })
/** Terminal status the barrier resolves with. */
export const ProbeTaskOutcome = Schema.Struct({ status: Schema.Literals(['done', 'failed']) })
/** Input of the gated server-record query. */
export const ProbeKey = Schema.Struct({ key: Schema.String })
/** Server-owned record returned by the gated query. */
export const ProbeRecord = Schema.Struct({
  key: Schema.String,
  values: Schema.Array(Schema.String),
})
/** One started save attempt and the idempotency key its task body observed. */
export const ProbeAttempt = Schema.Struct({
  key: Schema.String,
  value: Schema.String,
  idempotencyKey: Schema.String,
})
/** Visible probe state: per-key values (committed plus overlays) and started save attempts. */
export const ProbeState = Schema.Struct({
  values: Schema.Record(Schema.String, Schema.Array(Schema.String)),
  attempts: Schema.Array(ProbeAttempt),
})
/** Empty probe state for an isolated run. */
export const initialProbe = (): typeof ProbeState.Type => ({ values: {}, attempts: [] })
/**
 * Append a value to one key; used by the optimistic overlay and by local success commits.
 * Deliberately not idempotent, so a double-applied or revived overlay stays observable.
 */
export const appendValue =
  ({ key, value }: { key: string; value: string }) =>
  (s: typeof ProbeState.Type): typeof ProbeState.Type => ({
    ...s,
    values: { ...s.values, [key]: [...(s.values[key] ?? []), value] },
  })
/** Record a started save attempt. */
export const appendAttempt =
  (attempt: typeof ProbeAttempt.Type) =>
  (s: typeof ProbeState.Type): typeof ProbeState.Type => ({
    ...s,
    attempts: [...s.attempts, attempt],
  })

/** Create isolated numbered gates and the server record store behind `probeServer`. */
export const probeServer = () => {
  const records = new Map<string, string[]>()
  const gates = new Map<
    string,
    { started: number; outcomes: Map<number, boolean>; waiters: Map<number, (ok: boolean) => void> }
  >()
  const gate = ({ channel, key }: { channel: 'save' | 'fetch'; key: string }) => {
    const id = JSON.stringify([channel, key])
    let entry = gates.get(id)
    if (entry === undefined) {
      entry = { started: 0, outcomes: new Map(), waiters: new Map() }
      gates.set(id, entry)
    }
    return entry
  }
  /** Take the next call number synchronously at call start, then wait for its release. */
  const pass = (target: { channel: 'save' | 'fetch'; key: string }) =>
    Effect.suspend(() => {
      const entry = gate(target)
      const call = ++entry.started
      return Effect.promise(() => {
        const released = entry.outcomes.get(call)
        if (released !== undefined) return Promise.resolve(released)
        const { promise, resolve } = Promise.withResolvers<boolean>()
        entry.waiters.set(call, resolve)
        return promise
      })
    })
  const rejected = ({ channel, key }: { channel: 'save' | 'fetch'; key: string }) => ({
    _tag: 'RemoteRejected' as const,
    message: `Probe ${channel} rejected for ${key}`,
    id: key,
  })
  return {
    release: ({ channel, key, call, ok }: typeof ProbeRelease.Type) => {
      const entry = gate({ channel, key })
      entry.outcomes.set(call, ok)
      entry.waiters.get(call)?.(ok)
      entry.waiters.delete(call)
    },
    /** Gated save; a successful refetching save persists to the server record, not app state. */
    save: ({ key, value, refetch }: typeof ProbeSave.Type) =>
      pass({ channel: 'save', key }).pipe(
        Effect.flatMap((ok) =>
          ok === false
            ? Effect.fail(rejected({ channel: 'save', key }))
            : Effect.sync(() => {
                if (refetch === true) records.set(key, [...(records.get(key) ?? []), value])
              }),
        ),
      ),
    /** Gated read returning the record as it was when the call started, so stale reads differ. */
    fetch: ({ key }: typeof ProbeKey.Type) =>
      Effect.suspend(() => {
        const values = [...(records.get(key) ?? [])]
        return pass({ channel: 'fetch', key }).pipe(
          Effect.flatMap((ok) =>
            ok === true
              ? Effect.succeed({ key, values })
              : Effect.fail(rejected({ channel: 'fetch', key })),
          ),
        )
      }),
  }
}
