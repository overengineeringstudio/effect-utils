# AppControl for Swift

A Swift 6 package for typed application commands, revisioned query handles, tracked work, and development-only remote control. Requires macOS 15+ (typed-throws function references) and Swift 6.3; swift-syntax is pinned to 603.0.2. Add this directory as a SwiftPM dependency and depend on the `AppControl` product.

## Canonical Inbox shape

Domain values (`ViewState`, `Theme`, `Detail`) use `@ControlSchema` and synthesized Codable. Domain errors conform to `ControlFailure`; their schema-validated encoded value becomes `error.data` (see `InboxFailure` in the runnable example).

```swift
import AppControl
import Observation
import SwiftUI

@Controllable(app: "inbox")
@MainActor @Observable final class InboxModel {
    private var viewState = ViewState()
    private var stars: [String: Bool] = [:]
    private let server = InboxServer()

    /// Navigation, appearance and sync state rendered by the UI.
    @Query private var view: ViewState { viewState }
    /// Server detail; keeps the last value while revalidating.
    @Query(refetch: "refetchDetail")
    private func itemDetail(id: String) async throws(DetailError) -> Detail {
        try await server.detail(id: id)
    }
    /// Rendered detail with the committed optimistic star.
    @Query(project: itemDetail)
    private func detailView(_ detail: Detail, id: String) -> Detail {
        var projected = detail
        projected.starred = stars[id] ?? detail.starred
        return projected
    }
    /// Set light or dark appearance.
    @Command private func setTheme(theme: Theme) { viewState.theme = theme }
    /// Optimistically star an item; rolled back if the server refuses.
    @Command private func starRemote(id: String, starred: Bool) -> TaskRef {
        let before = stars[id]
        stars[id] = starred
        return task(key: id) { try await self.server.star(id: id, starred: starred) }
            rollback: { self.stars[id] = before }
    }
}

@main struct InboxApp: App {
    @State private var model = InboxModel()
    var body: some Scene {
        WindowGroup { InboxView(model: model) }.appControl(model)
    }
}
// Read: model.queries.detailView(id: id).value — AsyncValue<Detail>
// Write: try model.commands.starRemote(id: id, starred: true)
```

This abbreviated model assumes application-owned domain types and server. The complete fixture-backed application, UI, headless executable and tests are in `Examples/Inbox`.

## Semantics

- Raw operations are private. Generated `commands` and `queries` handles are the UI and transport boundary. Commands commit one frame; direct model mutation is not a supported write surface.
- `task { ... } rollback: { ... }` defaults its name to the executing command. `task("name", ...)` explicitly names secondary work. Work runs under a scope-owned supervisor.
- `task(key: id)` deduplicates pending work by command and string key **before optimistic apply**. Key expressions must be pure expressions of command inputs; the macro lifts them into command dispatch. Use one keyed task per command, with the default command name. A duplicate receives the existing TaskRef; a settled key can start new work.
- Rollback runs once before a failed/cancelled outcome and its committed frame are published, including work cancelled before it starts. Task outcomes are available as `model.queries.tasks.value` and `model.control.latestTask(command:key:)`.
- `@Query(refetch: "name")` registers a typed command with the query's input and TaskRef output. `@Query(project: source)` takes the source's available value as its first parameter; remaining parameters are the source input. Loading, stale values and structured failures are propagated automatically.
- Failures are `{tag,message,data?}`. Typed domain errors conform to `ControlFailure` and declare a schema; arbitrary errors use `CommandFailed`. Failed retries retain their prior error while loading. Command handles throw and also publish the failure to `.appControl(model)`'s native error presenter.
- `app.snapshot`, `returnQueries` and idle accept names or `{name,input}` selections. Their `queries` result is an ordered array of `{name,input,value}`, so the same query can appear with multiple inputs. `revision` belongs to the entire frame.
- `control.poll(every:whileVisible:command:)` schedules repeated commands. The visibility predicate is application-owned. Schedules are not tasks and do not block idle; each command may start tracked tasks. `stop()` cancels schedules and drains tracked work. `cancelPoll(_:)` stops an individual schedule.

## Owner configuration

Remote control is compiled into DEBUG builds only and owned by the scene lifetime (or `try await model.control.serve()` for a headless host). No GUI permissions are needed for headless tests.

- `APPCTL_STATE`: broker discovery JSON containing loopback port and token. Without it, discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, or `/tmp/appctl/broker.json`; missing implicit discovery leaves control disabled.
- `APPCTL_INSTANCE`: instance ID; defaults to app name plus process ID.
- `APPCTL_BUILD_ID`: build identity prefix; otherwise bundle build version, then `dev`. `machineVersion` appends a deterministic description hash. Display version uses the bundle short version, then `Development`.
- `APPCTL_UI_ATTACH`: optional JSON `{endpoint,targetId}` supplied by the UI owner.

## Verification

```sh
swift test -j 2
(cd Examples/Inbox && swift test -j 2)
```

Conformance uses a real TypeScript broker and the suite `3.1-realism-2` with the J4 array/P9 structured-error expectations. Point the ignored `Conformance/peer` symlink at an installed `@overeng/app-control` source checkout (or the round-2 protocol package; both expose `src/{broker,client,protocol}.ts`):

```sh
ln -s /path/to/installed/ts-peer Conformance/peer
bun test Conformance/external.test.ts
```

Build the example first; the runner starts a fresh broker and headless Inbox, waits for registration, runs the shared suite, and tears both down. `APPCTL_INBOX_EXECUTABLE` may override the executable path.

This is the repository's first standalone SwiftPM macro package. Existing Buck Swift rules cover plain Swift modules/XCTest, not swift-syntax compiler plugins or Swift Testing. SwiftPM owns these targets; no nonfunctional Buck alias or unverified projection is added. Linux `check:quick` does not replace macOS Swift acceptance.
