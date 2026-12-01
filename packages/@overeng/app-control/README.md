# @overeng/app-control

Typed commands and observable queries shared by React UI and development remote control. Effect and React are peers. Core schemas implement Standard Schema and provide JSON Schema 2020-12; use `standard` for other schema libraries or `effectSchemas` for Effect.

## Effect Atom

The domain module owns ordinary schemas, reducers and server effects; the control definition owns operation names and lifecycle policy.

```ts
import { Schema } from 'effect'
import { Atom } from 'effect/reactivity'

import { AtomApp, useQuery, useTask } from '@overeng/app-control/effect-atom'
import { enable, poll } from '@overeng/app-control/enable'

import * as D from './domain.ts'

export const createInbox = () =>
  AtomApp.make('inbox', D.initial(), ({ state, update }) => {
    const server = D.fakeServer()
    const itemDetail = AtomApp.asyncQuery(D.Id, D.Detail, server.detail, {
      description: 'Server detail.',
      refetch: 'refetchDetail',
      error: D.DetailError,
    })
    return {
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
          update(D.patchView(patch)),
        ),
        starRemote: AtomApp.command(D.Star, {
          apply: (input) => update(D.setStar(input.id, input.starred)),
          task: (input) => server.star(input),
          rollback: ({ id }, before: D.State) => update(D.setStar(id, before.stars[id] ?? false)),
          key: ({ id }) => id,
          error: D.DetailError,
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

Task commands reserve keyed single-flight before optimistic apply. Duplicate pending keys return the same TaskRef. On failure, rollback commits before the task fails once. Errors are `{tag,message,data?}` and declared tagged payloads are validated and discoverable. `commit` in the builder is the task-write spelling of `update`.
Unexpected errors outside a declared error schema settle as `{tag:'TaskFailed',message}` using the original error message. They release keyed flights, run rollback and publish query Failure states just like declared errors; error normalization never leaves pending work stranded.
The tasks query keeps the latest outcome per command/key. Broker task history and idle retain those outcomes, all pending work, and at most 100 recently settled tasks; older superseded receipts are discarded.

## Reducer-backed React

`@overeng/app-control/react` exports `reducerApp`, schema-aware `asyncQuery`/`projectedQuery`, `S` (Effect Schema), and the same three read hooks. Define `{name,initial,reduce,queries,commands,tasks?}`: synchronous queries are `[schema,selector]`, and command field schemas must match the corresponding reducer action payload exactly. A command dispatches `{...input,type:commandName}` as optimistic apply. Its optional task has `{run(input,context),rollback(input,before,error,context),key(input),error}`. Rollback returns a reducer action; context `commit(action)` handles later task writes. Synchronous task writes batch with optimistic apply; asynchronous completion writes publish later revisions. `test/reference` and the reducer binding tests are executable examples.

## Broker and CLI

`appctl broker` starts an authenticated loopback broker. `appctl --app inbox describe`, `query`, `invoke`, `snapshot`, `idle`, `tasks`, `logs` and `wait` expose the same protocol. Use `--json` for untruncated machine output. Parameterized snapshot selections and `--return-queries` accept JSON arrays. The broker and CLI run on Node 24 or Bun; no WebSocket package is needed. Limits: 1 MiB HTTP bodies, 8 MiB WebSocket messages and 16 MiB queued output. `/broker`, `/client` and `/transports/broker-client` support isolated integration hosts.
Default discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, or a per-user `appctl-<UID>` directory under the OS temporary directory. Default directories must be owned by the current user with mode `0700`; native readers also reject non-private files and symlinks. Explicit discovery-path overrides remain caller-owned.

Source distributions include generated `native/` JavaScript for Node, including Vite configuration and the installed CLI: Node never needs to strip TypeScript inside `node_modules`. Browser bundlers retain TypeScript source entries. Regenerate the module-preserving mirrors with `devenv tasks run genie:run`; `genie:check` checks freshness. Effect remains an external peer. React and `@types/react` are optional peers, required only when using the React bindings.

Both bindings re-export the public command, query, snapshot and control contract types, so exported app factories can keep inferred return types without references to private package source paths.

## Verification

`CI=1 vitest run`, `tsc --noEmit`, and `node src/check-node.ts`. Tests include the reference Inbox, black-box protocol conformance, task/error/snapshot cases, and real mounted React query/snapshot activation from Loading to Success without another application trigger. The draft protocol contract lives at `context/app-control/spec.md` in effect-utils. J1 concept targets and J4 snapshot arrays remain provisional, pending review; command-with-task slots (J2) are selected.
