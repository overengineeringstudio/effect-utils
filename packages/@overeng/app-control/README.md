# @overeng/app-control

Typed commands and observable queries shared by React UI and development remote control. Effect and React are peers. Core schemas implement Standard Schema and provide JSON Schema 2020-12; use `standard` for other schema libraries or `effectSchemas` for Effect.

## Effect Atom

The domain module owns ordinary schemas, reducers and server effects; the control definition owns operation names and lifecycle policy.

```ts
import { Effect, Schema } from 'effect'
import { Atom } from 'effect/reactivity'

import { AtomApp, useQuery, useTask } from '@overeng/app-control/effect-atom'
import { enable, poll } from '@overeng/app-control/enable'

import * as D from './domain.ts'

export const createInbox = () =>
  AtomApp.make('inbox', D.initial(), ({ state, commit }) => {
    const server = D.fakeServer()
    const itemDetail = AtomApp.asyncQuery(D.Id, D.Detail, server.detail, {
      description: 'Server detail.',
      refetch: 'refetchDetail',
    })
    return {
      errors: D.DetailError,
      queries: {
        view: Atom.make((get) => get(state).view).pipe(AtomApp.query(D.View)),
        itemDetail,
        detailView: AtomApp.projectedQuery(
          { itemDetail },
          (state: D.State, { itemDetail }, { id }) => ({
            ...itemDetail,
            starred: state.stars[id] ?? itemDetail.starred,
          }),
        ),
      },
      commands: {
        setTheme: AtomApp.command(Schema.Struct({ theme: D.View.fields.theme }), (patch) =>
          commit(D.patchView(patch)),
        ),
        starRemote: AtomApp.command(D.Star, {
          optimistic: ({ id, starred }) => D.setStar(id, starred),
          task: (input, ctx) =>
            server
              .star({ ...input, idempotencyKey: ctx.idempotencyKey })
              .pipe(Effect.tap(() => commit(D.setStar(input.id, input.starred)))),
          key: ({ id }) => id,
        }),
      },
    }
  })

const app = createInbox()
// In a React component:
const detail = useQuery(app.queries.detailView, { id: 'one' })
const latestStar = useTask(app.commands.starRemote, 'one')
// Tasks are data: pending/done/failed, input, key, result, structured error.
const scope = await enable(app, {
  resources: [poll(() => app.refetchActive(), 30_000, { whileVisible: true })],
})
// scope.dispose() on application teardown.
```

Configure Vite with `plugins: [appctl()]` from `@overeng/app-control/vite`. Remote control is disabled without the development marker; explicit `enable(app,{connection})` supports headless hosts and tests. UI code uses the same callable commands as remote clients, never a parallel action implementation.

`useQuery` returns `{value,revision}`. `useSnapshot(app,selections?)` reads a coherent frame. Selections may be query names or `{name,input}`; snapshot, invoke `returnQueries` and idle return `queries: [{name,input,value}]` under one revision. `AsyncValue` keeps stale values and structured errors through retries. A generated refetch command returns a TaskRef; `refetchActive()` refreshes subscribed keys.

Inside Effect Atom tasks, both `ctx.refetch(query, input)` and `AppTask.refetch(query, input)` accept the async-query descriptor declared in the builder. Both track child ownership and use the owning app's loader scope; no bound descriptor or manual lookup is needed.

`optimistic(input)` returns a pure immutable state transform, not a deep-merge object. The one-line `optimistic: ({ id, starred }) => D.setStar(id, starred)` above shares an ordinary domain updater. The library layers it over committed state; synchronous and projected queries, React hooks and agent queries all read that same visible state. Later commits rebase the active overlays. Confirmed state is committed or refetched by the task, not restored by an inverse patch.

**An overlay is released atomically in the revision that publishes the authoritative state reflecting its task.** `commit` is the default authoritative write inside a task: the overlay drops in that same commit revision, with no staged commits. `update` is the explicit escape hatch for non-authoritative progress or attempt records; it writes committed state without releasing an overlay, because such a record does not yet reflect the confirmed outcome. A task that confirms through refetch holds its overlay until its own child fetches land; every `AppTask.refetch` started through its task context is tracked automatically, so apps need no refresh barrier. An explicit refetch of the same query/input is latest-wins and transfers pending child barriers to the superseding fetch, whose landing releases those overlays atomically with the fresh data; activation fetches stay single-flight. The command TaskRef still settles with its server work. A failed child fetch marks only that query Failure and still releases the overlay; it never turns a successful command into a failure. `idle()` waits for child fetches.

With several child refetches, source outcomes stay staged until the overlay can leave in the same frame; a fetch task may already be done while its query remains Loading/stale. Shared pending sources coordinate their owners internally. Later refetches get ordered publication epochs after an outcome has staged: newer truth cannot overwrite older withheld truth out of order or keep extending its owners. No app-owned coordination is required.

Identical pending calls (command, structural key and validated input) join one TaskRef. Changed input for that key creates a new pending task and overlay, serialized behind its predecessor; same-key overlays stack in issue order. Same-key rule: **the same-key safety bound fires only on a successor's successful authoritative acknowledgement, and a failure removes only that task's own overlay.** A successful newer acknowledgement releases older same-key overlays no later than its own. Different keys are independent. Known limitation: a refetch-confirmed task A followed by a commit-confirmed task B on the same key can release A's overlay when B commits, briefly omitting A's intent until A's fetch lands; use one confirmation style per key. `idle()` waits for the entire serialized queue. `rollback` remains an optional escape hatch for non-overlay side effects and commits before the failed outcome is published.

Each task receives `ctx.idempotencyKey`; keyed identical failed retries reuse it. Changed input, a new invocation after success, another key or a new app instance gets a fresh UUID. There are no automatic retries. Reusing the key also replays a server-cached definitive rejection: idempotency is not a request to force another write. The server must enforce its own idempotency contract.

Declare `errors` once in the app definition. Per-query or per-command `errors` replaces that default, not extends it. Errors are `{tag,message,data?}`; declared payloads remain validated and discoverable. Unexpected errors normalize without throwing to `{tag:'TaskFailed',message}` using the original message, so flight cleanup, rollback and loader Failure transitions still run.

The tasks query exposes all pending tasks, including queued-behind tasks, and the latest outcome per command/key. Wire history and idle additionally retain at most 100 recently settled tasks; older superseded receipts are discarded. `commit` writes committed state; the builder's `state` atom reads the visible projection.

## Reducer-backed React

`@overeng/app-control/react` exports `reducerApp`, schema-aware `asyncQuery`/`projectedQuery`, `S` and the same three read hooks. Define `{name,initial,reduce,queries,commands,tasks?,errors?}`; synchronous queries are `[schema,selector]`, and command schemas must match their reducer action payload. A synchronous command commits its reducer action. A task may declare `optimistic(input) => (state) => state`; this suppresses the implicit committed action and installs a disposable overlay instead. `run(input,ctx)` receives `ctx.idempotencyKey`, committed-state `get()`, and `commit(action)` for confirmed writes. Without an overlay, a task command still commits its reducer action explicitly. Optional rollback may return an action for non-overlay side effects. Task `errors` overrides app `errors`. See the reducer binding tests for executable examples.

## Broker and CLI

`appctl broker` starts an authenticated loopback broker. `appctl --app inbox describe`, `query`, `invoke`, `snapshot`, `idle`, `tasks`, `logs` and `wait` expose the same protocol. Use `--json` for untruncated machine output. Parameterized snapshot selections and `--return-queries` accept JSON arrays. The broker and CLI run on Node 24 or Bun; no WebSocket package is needed. Limits: 1 MiB HTTP bodies, 8 MiB WebSocket messages and 16 MiB queued output. `/broker`, `/client` and `/transports/broker-client` support isolated integration hosts.
Default discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, or a per-user `appctl-<UID>` directory under the OS temporary directory. Default directories must be owned by the current user with mode `0700`; native readers also reject non-private files and symlinks. Explicit discovery-path overrides remain caller-owned.

Source distributions include generated `native/` JavaScript for Node, including Vite configuration and the installed CLI: Node never needs to strip TypeScript inside `node_modules`. Browser bundlers retain TypeScript source entries. Regenerate the module-preserving mirrors with `devenv tasks run genie:run`; `genie:check` checks freshness. Effect remains an external peer. React and `@types/react` are optional peers, required only when using the React bindings.

The mirrors preserve `process.env.NODE_ENV` as a runtime lookup, never the generator's build-time value. Generation with `NODE_ENV` unset, `test` or `production` must produce identical output; installed native enable remains disabled in production unless explicitly enabled.

Both bindings re-export the public command, query, snapshot and control contract types, so exported app factories can keep inferred return types without references to private package source paths.

## Verification

`CI=1 vitest run`, `tsc --noEmit`, and `node src/check-node.ts`. Tests cover the reference Inbox and protocol conformance; ordered overlays, serialized keyed tasks, retry identities and default/override errors; and real mounted React query/snapshot activation. The draft protocol contract is `context/app-control/spec.md` in effect-utils. J1's six synchronous/eight server-backed concept targets, J2's command-with-task shape and J4's snapshot arrays are selected; J3's Rust inference decision does not change this TypeScript package.
