# app-control

Typed operations over privately owned Rust state. An ops-only `impl` supplies the final operation-kind contract: `&self` is a query, `Fetch<T, E>` is an asynchronous query, and `&mut self` is a command. Domain models derive Serde and Schemars; operation descriptions come from Rust doc comments. Attributes declare metadata—projection, refetch, optimistic transforms, and error overrides—never operation kinds.

## Canonical Inbox operations

The complete executable domain and terminal UI are in [`inbox`](./inbox); this is its server-backed operation shape:

```rust
use app_control::{Fetch, TaskRef, Tasks};

#[app_control::app(name = "inbox", errors = InboxError)]
impl Inbox {
    /// Rendered navigation, settings and sync status.
    fn view(&self) -> View { self.view.clone() }

    /// Server detail; keeps the last value while revalidating.
    #[query(refetch = "refetch_detail")]
    #[errors(DetailError)]
    fn item_detail(&self, id: String) -> Fetch<Detail, DetailError> {
        let server = self.server.clone();
        Fetch::new(async move { Server::detail(server, id).await })
    }

    /// Rendered detail with the committed optimistic star.
    #[query(project = item_detail)]
    fn detail_view(&self, mut detail: Detail, id: String) -> Detail {
        detail.starred = self.stars.get(&id).copied().unwrap_or(detail.starred);
        detail
    }

    /// Set the appearance theme.
    fn set_theme(&mut self, theme: Theme) { self.view.theme = theme; }

    /// Optimistically star an item without mutating committed state first.
    #[optimistic(Self::optimistic_star)]
    fn star_remote(&mut self, id: String, starred: bool, tasks: &mut Tasks<Self>) -> TaskRef {
        let server = self.server.clone();
        tasks.keyed(&id).spawn_with(move |app| async move {
            let request_key = app.idempotency_key().expect("keyed flight").to_owned();
            Server::star(server, id.clone(), starred, request_key).await?;
            app.commit(move |state| { state.stars.insert(id, starred); }).await;
            Ok::<(), InboxError>(())
        })
    }
}

// Keep helpers outside the ops-only impl.
impl Inbox {
    fn optimistic_star(id: &str, starred: &bool) -> impl FnOnce(&mut Self) {
        let id = id.to_owned();
        let starred = *starred;
        move |state| { state.stars.insert(id, starred); }
    }
}
```

Generated methods use Rust names; wire operations use camelCase. A generated refetch command has the query's input and returns a `TaskRef`. Fetch tasks are named `<query>.fetch`; command tasks default to the command name. Keys are scoped by application and command. Identical input for a pending key joins that flight and returns its task reference. Changed input creates a new pending task serialized behind its predecessor for that key.

`Fetch` runs outside the state transaction. Task work that needs committed state changes uses the task application's `commit` method; no state borrow crosses an await. `TaskApp::refetch(query, input)` registers a tracked `<query>.fetch` child of the running task and returns its `TaskRef`.

Use task `commit` by default for authoritative state. `TaskApp::write` is the independent-write escape hatch for progress and attempts bookkeeping: it publishes a revision without acknowledging the task's overlay.

Fetch methods may request an injected `&app_control::TaskObserver<Self>` without adding a wire input. Clone this weak observer into the returned future and await `wait(task_id)` for event-driven outcomes. Loaders run while app state is borrowed, so they cannot receive `Control` or synchronously invoke its locking methods. An empty error enum used with `#[errors(NoErrors)]` opts out of app-default declared errors.

`app.tasks` returns the union of every pending task, the latest root task per command/key, and the last 100 settled tasks, displayed in issue order. The built-in `tasks` query keeps the latest root outcome per command/key.

Task work may return any serializable success value; the settled task exposes it as `result`. `Control::observe` and `TaskApp::observe` accept ordered `QuerySelection` arrays and passively queue an initial snapshot and every publication without activating queries or creating revisions. Unlike the latest-frame watch, this observation is lossless; drain it or drop it to bound memory. Observations hold the application weakly.

## Optimistic state and idempotent intents

An optimistic declaration is a pure input-to-state-transform factory, not a merge patch. The library applies task-owned transforms over committed state in issue order. Reads, projected queries, snapshots and watched frames all use that effective state; command bodies and task `commit` callbacks mutate committed state only. The state implements `Clone` when optimistic metadata is used; generated optimistic inputs must also be `Clone + Send`. Transformed fields must have value semantics: transforms must not mutate shared interior-mutable handles or perform I/O. Factories receive borrowed input arguments and produce `FnOnce(&mut State)` transforms; the library replays the factory when rebasing overlays.

A changed-input keyed re-issue adds its overlay after the earlier intent and queues its network work behind the previous task. Each overlay leaves atomically with the authoritative publication reflecting its task: a task `commit` drops it in that commit's revision, while refetch-based truth keeps it until the command and its child fetches settle. Completed cache results stay staged until their owning overlays can leave. Owners sharing a still-pending source epoch form a publication cohort; overlapping cohorts merge transitively and publish their fresh sources in one revision. Superseding still-pending work transfers its barriers. Refetching an already-staged source starts a new ordered epoch: later owners never extend an earlier cohort, and newer truth cannot overwrite earlier truth out of order. An earlier publication remains Loading/stale while a newer epoch is withheld; consecutive ready epochs may coalesce. The command's own `TaskRef` settles with the server call, not the refetch publications. Same-key predecessors never outlive a successfully acknowledged successor; unrelated owners remain independent unless they share an epoch. Failure drops only that task's overlay, rebasing later overlays; refetch failure is exposed when its ordered source epoch publishes. Optional `rollback` compensates committed side effects, not optimistic overlays.

Use one publication style per key. A refetch-based predecessor followed by a commit-based successor is released by the same-key bound, so its value can briefly disappear until its refetch lands; the library does not reconcile mixed publication styles.

The library creates an opaque app-scoped idempotency key and passes it through `TaskApp::idempotency_key()`. Reissuing an identical intent after failure starts a new task but reuses that intent's key. Changed input or an invocation after success gets a fresh key. There is no automatic retry policy. A server that cached a definitive rejection will return that rejection again when the same key is reused; idempotency is not a request to reconsider it.

`#[app(errors = InboxError)]` supplies the app's default domain error type and schema. `#[errors(DetailError)]` overrides an operation; an explicit error generic in `Fetch<T, E>` or `Result<T, E>` is also an override. Omitted error generics inherit the declared default. Handler and task errors are normalized against the chosen declared schema: raw Serde domain data first, then the common `{tag,message,data?}` envelope. A fetch, including one started by another command's refetch, uses its query's own declared errors. A failure matching neither becomes `TaskFailed` with the original message and no data; explicitly declaring the generic `app_control::Error` accepts any tag. Wire failures use the common envelope.

## Committed reads

`watch()` publishes whole revisioned frames. RPC snapshots, command `returnQueries`, and idle `returnQueries` accept both names and `{name,input}` selectors. Every snapshot uses one shape:

```json
{"revision":7,"queries":[{"name":"view","input":{},"value":{}},{"name":"detailView","input":{"id":"work-01"},"value":{"_tag":"Loading","stale":false}}]}
```

Two inputs to the same query remain separate entries. Projected asynchronous values share the source cache and revalidation identity, while reflecting committed local overlays. Revalidation retains stale successes and their previous structured error.

## Application lifetime and polling

The application handle owns its tasks and polling schedules. `Control::poll(command, input, every)` validates the command and input, then invokes it every positive interval (first tick after one interval; missed ticks are skipped) until shutdown. A schedule is not a task, so idle waits only for work its ticks start. Inbox polling uses keyed sync work so overlapping ticks cannot duplicate a pending batch.

`Control::shutdown()` is synchronous and idempotent. It fails pending tasks in reverse issue order, aborts their work and stops every poll. Task and query reads remain available afterwards; new invocations, fetches and polls fail with `InstanceDisconnected`. Developer control is transport only: a paused, disconnected or dropped session, or a hidden native window, never stops tasks or polls.

`host::run_with` is the library-owned native host. Its `configure` callback receives the application handle to register polls; the host then enables developer control and renders watched frames until Ctrl-C. The host scope shuts the application down at its true exit: on return, on a configure, frame or render error, and when its future is dropped or aborted. Missing developer control or a disconnected broker does not stop native rendering. See the Inbox entrypoint for its concrete terminal adapter:

```rust
app_control::host::run_with(
    app.control(),
    move |app| match poll_every {
        Some(every) => app.poll("sync", serde_json::json!({}), every),
        None => Ok(()),
    },
    move |frame| render(&frame),
)
.await?;
```

## Owner configuration

`enable()` reads `APPCTL_STATE` (broker discovery JSON), `APPCTL_INSTANCE` (owner instance identity), and optional JSON `APPCTL_UI_ATTACH`. `APPCTL_BUILD_ID` optionally prefixes the schema-derived machine version; its default is `dev`. Dropping the returned `DevSession` closes only its broker connection and subscription/wait workers; tasks and polls continue. Authentication tokens are not included in describe metadata.

## Tauri 2 and TypeScript

The `tauri` feature opts a consuming application into generated native command wrappers. The library does not depend on Wry or a graphical runtime. [`tauri-demo`](./tauri-demo) registers the generated handler list against a real Tauri builder, and its feature-gated tests exercise Tauri's official `MockRuntime` IPC dispatcher without a display, including a hidden window whose tasks and polls keep running until explicit shutdown. TypeScript bindings are generated from the same registered schemas, not a separately maintained command mirror.

## Repository integration and verification

These crates belong to `rust/Cargo.toml` and inherit its dependency and release policy. Their BUCK files are generated from Cargo by `BUCK.genie.ts`; `Cargo.lock` and Reindeer own third-party resolution. The library product uses the repository's existing Buck/Nix distribution boundary, not a parallel Cargo packaging system. Default Buck projections stay headless; the optional Tauri feature and its Linux SDK closure are exercised by the Nix-owned Cargo task.

From the repository root:

```sh
devenv tasks run buck2:rust-deps:generate
devenv tasks run genie:run
devenv shell -- cargo test --locked --manifest-path rust/Cargo.toml --workspace
devenv tasks run cargo:test:app-control
devenv tasks run check:quick
```

Generate and check the schema-derived bindings after building the terminal host:

```sh
devenv shell -- cargo build --locked --manifest-path rust/Cargo.toml --package inbox
rust/app-control/generate-bindings
rust/app-control/generate-bindings --check
tsc --strict --noEmit --target es2024 --module esnext --moduleResolution bundler --allowImportingTsExtensions rust/app-control/client.type-test.ts
```

The broker-routed conformance runner consumes the TypeScript reference peer rather than reimplementing its broker or assertions. Set `APP_CONTROL_PACKAGE_ROOT` to a checkout of `@overeng/app-control` with its declared test dependencies; use `APP_CONTROL_INBOX_BIN` for a nondefault Cargo target. Run that package's Vitest with `--disableConsoleIntercept --config rust/app-control/inbox/tests/vitest.config.mts` to retain the printed suite identifier and expect count, followed by Rust P9 checks. The current portable suite is `3.1-realism-4+j4-p9`.

The native lane is headless compilation and real IPC proof, not a launched graphical window. No Tauri 1 compatibility or external state-store adapter is claimed.

The 2026-12-03 Linux verification on dev3 passed 107 scoped native Rust tests plus one compile-fail doctest, including three headless Tauri IPC tests. Coverage includes restricted weak loader observers, atomic cohort publication, ordered source epochs, cohort-blocked same-key predecessors, lossless passive observation, optimistic/idempotency/error-default and application-lifetime semantics. Use the conformance receipt's current identifier, peer revision and expect count rather than older suite counts. A full workspace run encountered the existing pingping SSH-discovery test's `RemoteCommand` failure, also reproduced in isolation; no pingping sources are changed.
