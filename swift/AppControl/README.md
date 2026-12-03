# AppControl for Swift

A Swift 6 package for typed application commands, revisioned query handles, tracked work, and development-only remote control on macOS 15+ and iOS 18+. Swift 6.3 / swift-syntax 603.0.2 is the tested toolchain. Core state, tasks and protocol code do not import a GUI framework; the scene adapter guards AppKit and UIKit presenters separately and registers the actual platform.

## Supported consumer path

SwiftPM Git dependencies cannot select a repository subdirectory. Do **not** add the effect-utils Git URL as an SPM package URL: it has no root Package.swift. Materialize the chosen effect-utils revision with the owning megarepo's `mr` workflow, then add a local package at `repos/effect-utils/swift/AppControl` (relative to your project). The `mr` pin/lock owns the revision. Standalone checkouts can likewise use an explicit local path. Materialize the dependency **before** generating the Xcode project; a missing local package blocks even unrelated target builds. No separate Swift distribution repository is currently required.

## Canonical Inbox shape

Domain values (`ViewState`, `Theme`, `Detail`) use `@ControlSchema` and synthesized Codable. Domain errors conform to `ControlFailure`; their schema-validated encoded value becomes `error.data` (see `InboxFailure` in the runnable example).

```swift
import AppControl
import Observation
import SwiftUI

@Controllable(app: "inbox", errors: DetailError.self)
@MainActor @Observable final class InboxModel {
    private var viewState = ViewState()
    private let stars = ControlState<[String: Bool]>([:])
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
        projected.starred = stars.value[id] ?? detail.starred
        return projected
    }
    /// Set light or dark appearance.
    @Command private func setTheme(theme: Theme) { viewState.theme = theme }
    /// Optimistically star an item; discard this overlay when its task settles.
    @Command private func starRemote(id: String, starred: Bool) -> TaskRef {
        return task(key: id, optimistic: stars.patch { $0[id] = starred }) { context in
            try await self.server.star(id: id, starred: starred, idempotencyKey: context.idempotencyKey)
            self.stars.commit { $0[id] = starred }
        }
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
- `task { context in ... } rollback: { ... }` defaults its name to the executing command. `task("name", ...)` explicitly names secondary work. Work runs under a scope-owned supervisor.
- `ControlState<State>` separates committed **value-type** state from rendered `value`. `patch` is a state transform, not a shallow merge or a saved-state rollback. Task overlays stack in issue order and rebase over every authoritative `commit`; success, failure and cancellation drop only the settling task's overlay. Commit the server's authoritative result inside the task. Rollback is optional; when supplied, it runs once before failure publication, including cancellation before work starts.
- `task(key: id)` compares the **complete command input**, not just the string key. Identical pending input joins its TaskRef before apply. Changed input replaces that key's visible overlay immediately and queues its work behind the previous task; queued work counts as pending for idle. Other keys remain independent. Key expressions must be pure expressions of command inputs; the macro lifts them into dispatch. Use one default-named keyed task per command.
- The library mints `context.idempotencyKey` per logical keyed intent. Re-issuing identical input after failure reuses its key; changed input or a new call after success gets a fresh key. Keys belong to the app instance, never a global process namespace. Pass the token to the server's deduplication boundary. There are no automatic retries and no retry API.
- Task outcomes, including the idempotency key and structured failure, are data: `model.queries.tasks.value` and `model.control.latestTask(command:key:)`.
- `@Query(refetch: "name")` registers a typed command with the query's input and TaskRef output. `@Query(project: source)` takes the source's available value as its first parameter; remaining parameters are the source input. Loading, stale values and structured failures are propagated automatically.
- Failures are `{tag,message,data?}`. Typed domain errors conform to `ControlFailure` and declare a schema; arbitrary errors use `CommandFailed`. Failed retries retain their prior error while loading. Command handles throw and also publish the failure to `.appControl(model)`'s native error presenter.
- `app.snapshot`, `returnQueries` and idle accept names or `{name,input}` selections. Their `queries` result is an ordered array of `{name,input,value}`, so the same query can appear with multiple inputs. `revision` belongs to the entire frame.
- `control.poll(every:whileVisible:command:)` schedules repeated commands. The visibility predicate is application-owned. Schedules are not tasks and do not block idle; each command may start tracked tasks. `stop()` cancels schedules and drains tracked work. `cancelPoll(_:)` stops an individual schedule.
- Register one external settlement predicate with `control.setExternalIdle { ... }`. `app.idle` samples it synchronously on MainActor together with the pending task set and returns only when both are idle. Include UI transitions and the action-specific durable acknowledgement here; a perpetually busy global background-sync outbox is usually the wrong predicate. Do not start async work in the predicate. Selected lazy queries are started before idle is sampled.

## Query results and error schemas

Synchronous `@Query` properties/functions are **nonthrowing**. Represent a missing lookup as an optional (`@Query private func selected(id: String) -> Item?`) or a schema-backed result value. A throwing synchronous query is a macro error, not an RPC exception channel.

An `async throws` query instead returns `Snapshot<AsyncValue<Value>>` through its generated handle: `Loading{stale,value?,error?}`, `Success{value}`, or `Failure{error,value?}`. Previously successful values survive revalidation/failure, and the previous error survives a retry's loading state. `@Query(project:)` maps available values while preserving those states.

Use plural `errors` for an app default and declaration overrides:

```swift
@Controllable(app: "reader", errors: ReaderFailure.self)
@Query(errors: LookupFailure.self)
@Command(errors: PlaybackFailure.self)
```

These annotations select contracts for their respective declarations; see the compiled `Examples/PlatformSmoke` and runtime tests for complete bodies. Error types conform to `ControlFailure` and declare `controlSchema` (normally via `@ControlSchema`). Encoded data must match both the thrown type's schema and the selected app/declaration schema; a mismatch becomes `InvalidError`. Async output schemas include the selected error-data schema, and projected queries inherit their source's override unless they declare their own. Commands throw `{tag,message,data?}` and publish it to the guarded native scene presenter. J1/J3/J4 are final API decisions, not provisional compatibility options.

## Debug-only linking: absence is stronger than disabled startup

The library's DEBUG guard disables transport startup in Release, but an unconditional product link still carries dormant SDK code. To require **no SDK symbols** in a Release binary, exclude the adapter source with `#if DEBUG && APP_CONTROL`, keep the package dependency non-linking, and link its product object only in Debug.

This XcodeGen recipe was validated by the native iOS adopter:

```yaml
packages:
  AppControl:
    path: ../../../repos/effect-utils/swift/AppControl
targets:
  Reader:
    settings:
      configs:
        Debug:
          SWIFT_ACTIVE_COMPILATION_CONDITIONS: "$(inherited) DEBUG APP_CONTROL"
          OTHER_LDFLAGS: "$(inherited) $(BUILT_PRODUCTS_DIR)/AppControl.o"
    dependencies:
      - package: AppControl
        product: AppControl
        link: false
```

In the adapter, guard **imports, types, declarations and startup**, not only the call to `serve`. Preserve your other Debug flags/linker arguments. In a hand-maintained Xcode project, apply the equivalent non-linking package-product dependency and Debug-only linker input.

Assert the linked result, including embedded images:

```sh
scripts/check-release-absence.py /path/to/Release-iphonesimulator/Reader.app
# If needed, allow only a specific guarded source/object provenance string:
scripts/check-release-absence.py /path/to/Reader.app --source-provenance ReaderAppControl.swift
```

The check rejects SDK symbols, transport strings and linked images; the narrow provenance allowance never exempts symbols. A successful compile alone does not establish Release binary absence.

## Owner configuration

Transport attachment runs in DEBUG builds only and is owned by the scene lifetime (or `try await model.control.serve()` for a headless host). See the separate linking recipe above for Release **binary absence**. No GUI permissions are needed for headless tests.

- `APPCTL_STATE`: broker discovery JSON containing loopback port and token. Without it, discovery uses `$XDG_RUNTIME_DIR/appctl/broker.json`, or `/tmp/appctl/broker.json`; missing implicit discovery leaves control disabled.
- `APPCTL_INSTANCE`: instance ID; defaults to app name plus process ID.
- `APPCTL_BUILD_ID`: build identity prefix; otherwise bundle build version, then `dev`. `machineVersion` appends a deterministic description hash. Display version uses the bundle short version, then `Development`.
- `APPCTL_UI_ATTACH`: optional JSON `{endpoint,targetId}` supplied by the UI owner.

## Verification

```sh
swift test -j 2
(cd Examples/Inbox && swift test -j 2)
scripts/check-ios-simulator.sh
```

Conformance uses a real TypeScript broker and the suite `3.1-realism-2` with the J4 array/P9 structured-error expectations. Point the ignored `Conformance/peer` symlink at an installed `@overeng/app-control` source checkout (or the round-2 protocol package; both expose `src/{broker,client,protocol}.ts`):

```sh
ln -s /path/to/installed/ts-peer Conformance/peer
bun test Conformance/external.test.ts
```

Build the example first; the runner starts a fresh broker and headless Inbox, waits for registration, runs the shared suite, and tears both down. `APPCTL_INBOX_EXECUTABLE` may override the executable path.

The simulator gate uses `xcodebuild` with the iOS Simulator SDK and generic simulator destination to compile `Examples/PlatformSmoke`, a real local-package consumer exercising macros, parameterized/projected queries, errors, task contexts and the UIKit scene adapter. It requires Xcode; it does not boot a simulator, install an app or change permissions. DerivedData lives under ignored `tmp/ios-simulator`.

Launch readiness remains a bounded broker-registration metadata wait in the conformance driver. A process ID from `simctl launch` is not registration. The current broker peer has no registration-event subscription surface; event-based appctl readiness belongs there rather than in the Swift model API. No app command or durable-sync retry is performed by this wait.

This is the repository's first standalone SwiftPM macro package. Existing Buck Swift rules cover plain Swift modules/XCTest, not swift-syntax compiler plugins or Swift Testing. SwiftPM owns these targets; no nonfunctional Buck alias or unverified projection is added. Linux `check:quick` does not replace macOS Swift acceptance.
