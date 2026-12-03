# Application control — draft specification

Status: draft protocol v3.1 / TypeScript library contract. Vision and requirements await Johannes; this document does not establish either.

## Definition and observation

`defineApp` owns typed callable command handles, query handles, JSON-RPC discovery and one committed revision counter. A state port supplies committed `get` and commit subscriptions; an optional adapter-only `project` publishes visible state without committing it. `AtomApp.make` adapts Effect atoms without exposing mutable application state. Effect and React are peers; the core schema boundary is Standard Schema plus JSON Schema 2020-12 (`OpSchema`, `standard`, `effectSchemas`). Duplicate Effect namespaces are rejected rather than silently coerced.

Queries return `{value,revision}`. `asyncQuery(input,value,load,options)` caches by validated input. Its `AsyncValue` is Loading, Success or Failure; stale values survive refetch and failures, including the previous structured error while retrying. `projectedQuery({sources},select,options)` combines visible local state and source values, with input/value inferred from the source unless overridden. Descriptions use options or schema annotations, never positional strings.

Snapshot selections are names or `{name,input}`. `snapshot`, command `returnQueries` and idle `returnQueries` produce one top-level `revision` and an array `queries: [{name,input,value}]`, preserving multiple inputs of the same query. The entire frame observes one committed state. Query `peek` and application `peekSnapshot` are passive: uncached sources appear Loading without starting work, allocating tasks or publishing. React hooks use these passive reads during render; commit-phase subscriptions activate loaders and track active keys. Imperative `get` and `snapshot` retain eager loading.

## Commands and tasks

Synchronous commands validate input and publish one committed revision. Task commands use `{optimistic?,apply?,task,rollback?,key?,errors?}`. `optimistic(input)` creates a pure immutable state transform; it does not write committed state. Active transforms stack in issue order over committed state and rebase on subsequent commits. All app, React and agent reads observe the same visible projection. Rollback is an optional escape hatch for non-overlay effects.

**An overlay is released atomically in the revision that publishes the authoritative state reflecting its task.** Task-context `commit` is the default authoritative write: the overlay drops in that same commit revision, with no staged commits. `update` is the explicit escape hatch for non-authoritative progress or attempt records; it writes committed state without releasing an overlay. A refetch-confirmed task holds its overlay until its automatically tracked children land. Task outcome, cache outcome/pending transition, ownership bookkeeping and publication share one serialized settle path; loader work never changes publishable cache state. A fetch TaskRef may be done while its query remains Loading/stale because another owned child still blocks publication. Command TaskRefs settle with their own work, independently of child publication. Child failures surface on their query, never on a successful command; once the owned children settle, the affected overlay is dropped without acknowledging older same-key overlays. Idle waits for child work.

Settled source outcomes are staged until their owning overlays can release; unrelated revisions cannot expose fresh truth under those overlays. Owners sharing a still-pending source form a publication cohort, transitively across overlapping sources. Ready cohort overlays release with all their authoritative sources in one revision. Activation is single-flight; explicit refetch is latest-wins for pending work, transferring pending-child barriers to its replacement. Once an outcome has staged, a later refetch starts a new ordered source epoch instead of extending the older outcome's owners. **A newer epoch never overwrites an older one out of order.** Consecutive ready epochs may coalesce into one revision, consumed in order; an older epoch publishing ahead of a withheld/in-flight newer epoch appears Loading/stale with the older authoritative value, retaining the newer overlay. New owners cannot starve already-staged truth, even while an earlier command body remains pending. Existing owners must still finish their work; infinite supersession of a fetch that never stages can defer its landing by the explicit latest-wins policy.

A ready same-key successor cannot acknowledge a completed predecessor whose refetch children have all settled while its staged truth remains withheld by a publication cohort. Its acknowledgement waits for that cohort, transitively. Predecessors with pending refetch children retain the existing same-key liveness bound.

An identical pending command, structural key and validated input joins its existing TaskRef without repeating apply or installing another overlay. Changed input for that key reserves a distinct pending task and overlay, serialized behind its predecessor; same-key overlays stack. **The same-key safety bound fires only on a successor's successful authoritative acknowledgement, and a failure removes only that task's own overlay.** A successful newer acknowledgement releases older same-key overlays no later than its own. Different keys are independent. Accepted limitation: a refetch-confirmed task followed by a commit-confirmed task on the same key can release the earlier overlay at the later commit, briefly omitting its intent until its fetch lands; one confirmation style per key avoids this. Tasks view and idle include queued-behind tasks immediately. Default task names equal command names; fetch task names are `<query>.fetch`.

Every command task receives a UUID `ctx.idempotencyKey`. An identical failed keyed intent reuses its UUID; changed input, a different key, an invocation after success, or a new app instance gets a fresh UUID. Returning to an old input after an intervening different intent is a new intent. There are no automatic retries or persisted identities. A server may cache a definitive rejection and return that rejection again when its key is reused; this is intentional idempotent behavior, not a bypass of server policy.

Rollback receives input, prior committed state, the structured error and task context; it commits before the task transitions to failed once, with that same error. Task outcomes remain data through the tasks query and `useTask(command,key)`, including input, key, idempotency key, result and structured failure. Errors are `{tag,message,data?}`. App-level `errors` supplies the default; per-query/per-command `errors` replaces it. Projected queries otherwise derive their source error contracts. Declared tagged schemas validate data and appear in operation discovery. Generated refetch commands advertise `refetches`; keyed commands advertise their key contract.
An unexpected error that fails its declared schema normalizes to `{tag:'TaskFailed',message}` with the original error message, without invalid payload data. Normalization is nonthrowing: apply failure releases its keyed flight, task failure still rolls back before failing, and loader failure settles its async state rather than leaving Loading. Async-state error schemas admit this generic fallback while still validating declared payloads.
The tasks query retains all pending tasks and the latest outcome for every command/key. Wire task history and idle retain these plus a bounded window of 100 recently settled tasks; older superseded outcomes and their receipts are discarded.

`asyncQuery(...,{refetch:'name'})` generates the named refetch command. `refetchActive()` refreshes keys with live subscribers. `poll(command,every,{whileVisible})` owns a timer, not a task: idle waits only for work already started by ticks. Enable owns explicitly supplied schedule resources and tears them down with the application scope.
Fetched web owner configuration receives a stable per-page instance suffix, so tabs sharing one Vite server register distinct instances. Explicit connection identities remain caller-selected. Enable failure releases acquired transport, every supplied resource and the application; cleanup failures are aggregated without losing the original failure.

## Development protocol and packaging

The loopback broker authenticates owner/client attachment with a broker token, selects app instances explicitly when ambiguous, and routes JSON-RPC 2.0. Discovery includes machine build identity and schemas. The development Vite plugin `appctl()` supplies owner configuration; `enable` leaves production remote access disabled. Dispose removes subscriptions, closes transport and releases owned resources. The `appctl` CLI supports Node 24 and Bun; source distributions provide freshness-gated JavaScript mirrors for Node-hosted exports, so installed packages never require TypeScript stripping inside `node_modules`. Browser bundlers retain erasable TypeScript source. Ajv imports are NodeNext-safe; `@types/react` is an optional peer for isolated source-package type resolution.
Default discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, falling back to an OS-temporary `appctl-<UID>` directory. Default directories must be current-user-owned with mode `0700`; native readers reject non-private files and symlinks. Explicit discovery paths are caller-owned. React and its type declarations are optional peers for non-React core, broker and CLI consumers.

Package exports are core, `/effect-atom`, `/react`, `/vite`, `/enable`, `/broker`, `/client`, `/cli` and `/transports/broker-client`. Public command, query, snapshot and control types are exported through canonical binding/core entrypoints so inferred app factory declarations remain portable. `reducerApp` commits declared reducer actions for synchronous commands. Its task slots accept pure `optimistic` transforms instead of implicitly committing that action; task context `commit(action)` writes confirmed state, and optional rollback returns an action for non-overlay effects. Both bindings share the same query/snapshot/task read hooks and error defaults. Swift and Rust are outside this package's present contract. Package tests contain the real Inbox and black-box conformance cases, alongside a plain-Node loading check.

## Binding example

Inside an Effect Atom builder, a domain `stagePatch(input)` is a pure state transform and `commit` writes confirmed state:

```ts
const setStage = AtomApp.command(SetStage, {
  key: ({ itemId }) => itemId,
  optimistic: (input) => stagePatch(input),
  task: (input, ctx) =>
    server
      .setStage({ ...input, idempotencyKey: ctx.idempotencyKey })
      .pipe(Effect.tap(() => commit(stagePatch(input)))),
})
return { errors: DomainError, queries, commands: { setStage } }
```

## Design decisions

- J1 is selected: six concepts for synchronous apps and eight for server-backed apps, counted with rule U (physical app-owned control call-site lines counted once; domain bodies and ordinary read/call sites excluded).
- J2 is selected: command-with-task slots, not a separate mutation abstraction.
- J3's Rust inference decision is selected but has no TypeScript surface here.
- J4 is selected: snapshot query results are arrays, not a second parameterized side channel.
- T01: pure state transforms avoid deep/shallow merge ambiguity; overlays retain their own task ownership rather than restoring a captured whole-state snapshot.
- T02: failed-intent UUID reuse prefers server idempotency, including cached rejections, over silently minting a second write identity.
- DQ1: Johannes must approve the owning vision and requirements before this draft becomes a frozen v1 contract.
