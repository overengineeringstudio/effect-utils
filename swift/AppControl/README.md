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
- `task { context in ... } rollback: { ... }` defaults its name to the executing command. Work runs under a scope-owned supervisor. The default task write boundary is `context.commit { ... }`: it acknowledges the task's overlay and publishes authoritative state in one revision. Use `context.update { ... }` only for independent writes such as progress/attempt records; it publishes without acknowledging the task.
- `ControlState<State>` separates committed **value-type** state from rendered `value`. `patch` is a state transform, not a shallow merge or saved-state rollback. Overlays stack in issue order, including on the same key. An authoritative `ControlState.commit` inside task work absorbs that task's transform into base state in the same revision, avoiding duplicate accumulation. Alternatively, `context.refetch { refetchItemDetail(id: id) }` keeps the overlay until child refreshes land without delaying the command TaskRef outcome. Fresh query data and overlay removal publish in one revision. Failure drops only the failed task's overlay; remaining overlays rebase.
- `task(key: id)` compares the **complete command input**, not just the string key. Identical pending input joins its TaskRef before apply. Changed input stacks a new transform and queues network work behind the prior command task, not its refetch children. Each overlay waits only for its own authoritative publication; there is no whole-chain retention. A successful successor acknowledgement normally releases predecessor overlays no later than its own. The shared contract prevents refetch-confirmed acknowledgements from splitting staged shared-source cohorts; Swift additionally preserves these cohorts for explicit commits. A successor failure removes only its own overlay, leaving an accepted predecessor's refetch-held overlay intact. Different keys remain independent. Key expressions must be pure command-input expressions; use one default-named keyed task per command.
- **Known limitation:** outside staged shared-source cohorts, mixing refetch-based and direct-commit truth on one key can briefly hide a predecessor's value: a commit-based successor releases the predecessor overlay before that predecessor's fetch lands. Use one authoritative-publication style per key. No extra cross-style retention machinery is provided.
- The library mints `context.idempotencyKey` per logical keyed intent. Re-issuing identical input after failure reuses its key; changed input or a new call after success gets a fresh key. Keys belong to the app instance, never a global process namespace. Pass the token to the server's deduplication boundary. There are no automatic retries and no retry API.
- Command/fetch task records include their complete input, idempotency key, serializable `result` and structured failure: `model.queries.tasks.value` and `model.control.latestTask(command:key:)`. Return a value from `task { _ in return summary }` to publish a result on success; Void tasks publish `null`. `try await model.control.taskOutcome(task.id)` subscribes to one terminal outcome without polling; cancellation unregisters the observer. History retains all pending tasks, the latest per command/key, and the last 100 settled records.
- Every async query generates a private `refetch<Query>(…) -> TaskRef` helper for `context.refetch`. `@Query(refetch: "name")` additionally registers a typed command with the query's input and TaskRef output. Explicit refetch is latest-wins for the same query/input; ordinary activation stays single-flight. Owned child barriers transfer to a superseding fetch. `@Query(project: source)` maps the source's available value while preserving loading, stale values and structured failures.
- A resolved child fetch can be `done` while its query remains Loading/stale. Fresh sibling outcomes stay staged until their owning overlay can be released. Owners sharing a source form transitive publication cohorts: their required work settles, then their staged sources and overlay removals publish in one revision. Independent sources and owners are not coupled.
- Refetching an already-staged source starts a new ordered publication epoch; it cannot extend an older cohort. Newer truth never overtakes an older blocked epoch. Earlier truth appears as Loading/stale while a newer epoch remains withheld, with only the newer overlays still applied.
- `control.observeSnapshots(selections, observer:)` returns an initial passive J4 frame and an observer ID. It captures every committed frame synchronously without adding a revision; call `removeSnapshotObserver(id)` when finished.
- Failures are `{tag,message,data?}`. Declared typed errors conform to `ControlFailure`; undeclared errors and schema mismatches use `TaskFailed` with a message and no data. Failed refetches retain their prior error while loading. Command handles throw and also publish the failure to `.appControl(model)`'s native error presenter.
- `app.snapshot`, `returnQueries` and idle accept names or `{name,input}` selections. Their `queries` result is an ordered array of `{name,input,value}`, so the same query can appear with multiple inputs. `revision` belongs to the entire frame.
- `control.poll(every:whileVisible:command:)` schedules repeated commands. The visibility predicate is application-owned. Schedules are not tasks and do not block idle; each command may start tracked tasks. Scene backgrounding detaches only the Debug transport; polls and in-flight work survive foregrounding. Real scope teardown calls `stop()`, which cancels schedules and fails pending jobs in reverse issue order. `cancelPoll(_:)` stops an individual schedule.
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

These annotations select contracts for their respective declarations; see the compiled `Examples/PlatformSmoke` and runtime tests for complete bodies. Error types conform to `ControlFailure` and declare `controlSchema` (normally via `@ControlSchema`). Encoded data must match both the thrown type's schema and the selected app/declaration schema; an undeclared error or mismatch becomes `TaskFailed` with no data. Async output schemas include the selected error-data schema, and projected queries inherit their source's override unless they declare their own. Commands throw `{tag,message,data?}` and publish it to the guarded native scene presenter. J1/J3/J4 are final API decisions, not provisional compatibility options.

## Linking canonical models versus Debug-only adapters

**Canonical-shape apps link AppControl unconditionally.** Their model, generated command/query handles and `ControlState` are the production write path, so the product must remain linked in Release. Only transport startup is DEBUG-gated; dormant SDK symbols may remain. Use a normal linking package-product dependency, not `link: false`.

The separate **adapter pattern** keeps the production model independent of AppControl and compiles the entire control adapter out of Release. Only this pattern can require **no SDK symbols**: exclude adapter source with `#if DEBUG && APP_CONTROL`, keep the package dependency non-linking, and link its product object only in Debug.

The following XcodeGen recipe was validated for an adapter-style native iOS adopter; it is not the linking recipe for the canonical model above:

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

Conformance uses a real TypeScript broker and the vendored suite `3.1-realism-4+j4-p9`. Its numbered gates cover fallback errors, same-key stacking, idempotency, task outcomes, latest-wins refetches, multi-child publication, shared-owner cohorts and same-tick unrelated settlement without timing sleeps. Batch probes capture transient committed frames, not only final state. The suite records its canonical source fingerprint; only Bun/peer imports differ. Point the ignored `Conformance/peer` symlink at an installed `@overeng/app-control` source checkout (or the round-2 protocol package; both expose `src/{broker,client,protocol}.ts`):

```sh
ln -s /path/to/installed/ts-peer Conformance/peer
ln -s peer/node_modules Conformance/node_modules
bun test Conformance/external.test.ts
```

Build the example first; the runner starts a fresh broker and headless Inbox, waits for registration, runs the shared suite, and tears both down. `APPCTL_INBOX_EXECUTABLE` may override the executable path.

The simulator gate uses `xcodebuild` with the iOS Simulator SDK and generic simulator destination to compile `Examples/PlatformSmoke`, a real local-package consumer exercising macros, parameterized/projected queries, errors, task contexts and the UIKit scene adapter. It requires Xcode; it does not boot a simulator, install an app or change permissions. DerivedData lives under ignored `tmp/ios-simulator`.

Launch readiness remains a bounded broker-registration metadata wait in the conformance driver. A process ID from `simctl launch` is not registration. The current broker peer has no registration-event subscription surface; event-based appctl readiness belongs there rather than in the Swift model API. No app command or durable-sync retry is performed by this wait.

This is the repository's first standalone SwiftPM macro package. Existing Buck Swift rules cover plain Swift modules/XCTest, not swift-syntax compiler plugins or Swift Testing. SwiftPM owns these targets; no nonfunctional Buck alias or unverified projection is added. Linux `check:quick` does not replace macOS Swift acceptance.
