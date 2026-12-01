# Application control — draft specification

Status: draft protocol v3.1 / TypeScript library contract. Vision and requirements await Johannes; this document does not establish either.

## Definition and observation

`defineApp` owns typed callable command handles, query handles, JSON-RPC discovery and one committed revision counter. A state port supplies `get` and projection-visible commit subscriptions. `AtomApp.make` adapts Effect atoms without exposing mutable application state. Effect and React are peers; the core schema boundary is Standard Schema plus JSON Schema 2020-12 (`OpSchema`, `standard`, `effectSchemas`). Duplicate Effect namespaces are rejected rather than silently coerced.

Queries return `{value,revision}`. `asyncQuery(input,value,load,options)` caches by validated input. Its `AsyncValue` is Loading, Success or Failure; stale values survive refetch and failures, including the previous structured error while retrying. `projectedQuery({sources},select,options)` combines committed local state and source values, with input/value inferred from the source unless overridden. Descriptions use options or schema annotations, never positional strings.

Snapshot selections are names or `{name,input}`. `snapshot`, command `returnQueries` and idle `returnQueries` produce one top-level `revision` and an array `queries: [{name,input,value}]`, preserving multiple inputs of the same query. The entire frame observes one committed state. Query `peek` and application `peekSnapshot` are passive: uncached sources appear Loading without starting work, allocating tasks or publishing. React hooks use these passive reads during render; commit-phase subscriptions activate loaders and track active keys. Imperative `get` and `snapshot` retain eager loading.

## Commands and tasks

Synchronous commands validate input and publish one committed revision. Task commands use `{apply,task,rollback?,key?}`: reserve the keyed single-flight slot before optimistic apply, capture the preceding state, return a TaskRef and run work. A command with the same pending key returns the existing TaskRef without repeating apply. A failed key may start a new task. Default task names equal command names; fetch task names are `<query>.fetch`.

Rollback receives input, prior state and structured error; it commits before the task transitions to failed once, with that same error. Task outcomes remain data, available through the tasks query and `useTask(command,key)`, including input, key, result and structured failure. Errors are `{tag,message,data?}`; declared tagged error schemas validate data and appear in operation discovery. Generated refetch commands advertise `refetches`; keyed commands advertise their key contract.
An unexpected error that fails its declared schema normalizes to `{tag:'TaskFailed',message}` with the original error message, without invalid payload data. Normalization is nonthrowing: apply failure releases its keyed flight, task failure still rolls back before failing, and loader failure settles its async state rather than leaving Loading. Async-state error schemas admit this generic fallback while still validating declared payloads.
The tasks query retains the latest outcome for every command/key. Wire task history and idle retain these latest outcomes and all pending work, plus a bounded window of 100 recently settled tasks; older superseded outcomes and their receipts are discarded.

`asyncQuery(...,{refetch:'name'})` generates the named refetch command. `refetchActive()` refreshes keys with live subscribers. `poll(command,every,{whileVisible})` owns a timer, not a task: idle waits only for work already started by ticks. Enable owns explicitly supplied schedule resources and tears them down with the application scope.
Fetched web owner configuration receives a stable per-page instance suffix, so tabs sharing one Vite server register distinct instances. Explicit connection identities remain caller-selected. Enable failure releases acquired transport, every supplied resource and the application; cleanup failures are aggregated without losing the original failure.

## Development protocol and packaging

The loopback broker authenticates owner/client attachment with a broker token, selects app instances explicitly when ambiguous, and routes JSON-RPC 2.0. Discovery includes machine build identity and schemas. The development Vite plugin `appctl()` supplies owner configuration; `enable` leaves production remote access disabled. Dispose removes subscriptions, closes transport and releases owned resources. The `appctl` CLI supports Node 24 and Bun; source distributions provide freshness-gated JavaScript mirrors for Node-hosted exports, so installed packages never require TypeScript stripping inside `node_modules`. Browser bundlers retain erasable TypeScript source. Ajv imports are NodeNext-safe; `@types/react` is an optional peer for isolated source-package type resolution.
Default discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, falling back to an OS-temporary `appctl-<UID>` directory. Default directories must be current-user-owned with mode `0700`; native readers reject non-private files and symlinks. Explicit discovery paths are caller-owned. React and its type declarations are optional peers for non-React core, broker and CLI consumers.

Package exports are core, `/effect-atom`, `/react`, `/vite`, `/enable`, `/broker`, `/client`, `/cli` and `/transports/broker-client`. Public command, query, snapshot and control types are exported through canonical binding/core entrypoints so inferred app factory declarations remain portable. `reducerApp` uses declared reducer actions as optimistic apply and per-command task slots; rollback returns a reducer action, and task context `commit` writes subsequent actions through the same revision owner. Both bindings share the same query/snapshot/task read hooks. Swift and Rust are outside this package's present contract. Package tests contain the real Inbox and black-box conformance cases, alongside a plain-Node loading check.

## Provisional decisions

- J2 is selected: command-with-task slots, not a separate mutation abstraction.
- J1 is provisional, pending review: six concepts for synchronous apps and eight for server-backed apps, counted with rule U (physical app-owned control call-site lines counted once; domain bodies and ordinary read/call sites excluded).
- J4 is provisional, pending review: snapshot query results are arrays, not a second parameterized side channel.
- DQ1: Johannes must approve the owning vision and requirements before this draft becomes a frozen v1 contract.
