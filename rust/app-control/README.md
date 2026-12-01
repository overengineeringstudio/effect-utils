# app-control

Typed operations over privately owned Rust state. An ops-only `impl` supplies the contract: `&self` is a query, `Fetch<T, E>` is an asynchronous query, and `&mut self` is a command. Domain models derive Serde and Schemars; operation descriptions come from Rust doc comments. Only projection and refetch metadata need attributes.

## Canonical Inbox operations

The complete executable domain and terminal UI are in [`inbox`](./inbox); this is its server-backed operation shape:

```rust
use app_control::{Fetch, TaskRef, Tasks};

#[app_control::app(name = "inbox")]
impl Inbox {
    /// Rendered navigation, settings and sync status.
    fn view(&self) -> View { self.view.clone() }

    /// Server detail; keeps the last value while revalidating.
    #[query(refetch = "refetch_detail")]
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

    /// Optimistically star an item, restoring its prior value on rejection.
    fn star_remote(&mut self, id: String, starred: bool, tasks: &mut Tasks<Self>) -> TaskRef {
        let before = self.stars.insert(id.clone(), starred);
        let (server, key) = (self.server.clone(), id.clone());
        tasks.keyed(&key)
            .rollback(move |state| {
                match before {
                    Some(value) => { state.stars.insert(key, value); }
                    None => { state.stars.remove(&key); }
                }
            })
            .spawn(async move { Server::star(server, id, starred).await })
    }
}
```

Generated methods use Rust names; wire operations use camelCase. A generated refetch command has the query's input and returns a `TaskRef`. Fetch tasks are named `<query>.fetch`; command tasks default to the command name. Keys are scoped by command. Repeating a pending key returns the existing task reference without starting more work; when rollback is supplied, the duplicate optimistic mutation is restored before publication. Without rollback, mutations preceding `keyed` remain the command author's responsibility. Rollback commits before the task publishes failure. Task outcomes remain inspectable as data, including structured errors with optional `data`.

`Fetch` runs outside the state transaction. Task work that needs committed state changes uses the task application's `commit` method; no state borrow crosses an await. Serde-tagged domain errors preserve their tag and payload through tasks and asynchronous values.

## Committed reads

`watch()` publishes whole revisioned frames. RPC snapshots, command `returnQueries`, and idle `returnQueries` accept both names and `{name,input}` selectors. Every snapshot uses one shape:

```json
{"revision":7,"queries":[{"name":"view","input":{},"value":{}},{"name":"detailView","input":{"id":"work-01"},"value":{"_tag":"Loading","stale":false}}]}
```

Two inputs to the same query remain separate entries. Projected asynchronous values share the source cache and revalidation identity, while reflecting committed local overlays. Revalidation retains stale successes and their previous structured error.

`poll` belongs to the enabled owner scope. Its schedule is not a task, so idle waits only for work started by ticks, never for a repeating schedule. The library-owned `host::run` binds enabled lifetime, watched rendering, host input, disconnects, and shutdown; see the Inbox entrypoint for its concrete terminal adapter. Missing developer control or a disconnected broker does not stop native rendering. Inbox polling uses keyed sync work so overlapping ticks cannot duplicate a pending batch.

## Owner configuration

`enable()` reads `APPCTL_STATE` (broker discovery JSON), `APPCTL_INSTANCE` (owner instance identity), and optional JSON `APPCTL_UI_ATTACH`. `APPCTL_BUILD_ID` optionally prefixes the schema-derived machine version; its default is `dev`. Dropping the enabled guard disconnects its transport and cancels its polling schedules, without cancelling domain tasks. Authentication tokens are not included in describe metadata.

## Tauri 2 and TypeScript

The `tauri` feature opts a consuming application into generated native command wrappers. The library does not depend on Wry or a graphical runtime. [`tauri-demo`](./tauri-demo) registers the generated handler list against a real Tauri builder, and its feature-gated tests exercise Tauri's official `MockRuntime` IPC dispatcher without a display. TypeScript bindings are generated from the same registered schemas, not a separately maintained command mirror.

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

The broker-routed conformance runner deliberately consumes the TypeScript reference peer rather than reimplementing its broker or assertions. Set `APP_CONTROL_PACKAGE_ROOT` to a checkout of `@overeng/app-control` containing `test/conformance.ts`, with its declared test dependencies installed; set `APP_CONTROL_INBOX_BIN` to the built executable if using a nondefault Cargo target directory. Invoke that package's Vitest runner with `--config rust/app-control/inbox/tests/vitest.config.mts`. It prints the actual suite identifier and expect count, followed by Rust-specific P9 checks. The reference suite is `3.1-realism-2` plus J4/P9; no historical prototype count substitutes for a current run.

The native lane is headless compilation and real IPC proof, not a launched graphical window. No Tauri 1 compatibility or external state-store adapter is claimed.

Verified on Linux with 46 Rust tests, including two headless Tauri IPC tests. The reference broker suite `3.1-realism-2+j4-p9` passed 1,438 expects; the Rust P9 checks brought the total to 1,446. Generated bindings and their strict TypeScript contract assertions were checked. A full workspace run encountered the existing pingping SSH-discovery test's `RemoteCommand` failure, also reproduced in isolation; no pingping sources are changed.
