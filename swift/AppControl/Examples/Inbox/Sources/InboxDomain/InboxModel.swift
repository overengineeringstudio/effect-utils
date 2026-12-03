import Foundation
import Observation
import AppControl

@Controllable(app: "inbox", errors: InboxFailure.self)
@MainActor @Observable public final class InboxModel {
    private var records: [Item]
    private let delivery: [Item]
    private let server: InboxServer
    private var folder = Folder.all
    private var filter = Filter.all
    private var theme = Theme.light
    private var density = Density.comfortable
    private var selectedID: String?
    private var toast: String?
    private var settingsOpen = false
    private var syncStatus = SyncStatus.idle
    private var syncBatch = 0
    private var undoQueue: [String] = []
    private var badges = FolderBadges(work: 0, personal: 0)
    private var unreadCount = 0
    private let starState: ControlState<[String: Bool]>
    private let probe = ControlState(ProbeState())
    private let probes = ProbeServer()
    private var probeAttempts: [ProbeAttempt] = []

    public init() throws {
        guard let fixtures = Bundle.module.url(forResource: "Fixtures", withExtension: nil) else {
            throw CocoaError(.fileNoSuchFile)
        }
        func load<T: Decodable>(_ name: String, as type: T.Type) throws -> T {
            try JSONDecoder().decode(type, from: Data(contentsOf: fixtures.appendingPathComponent(name)))
        }
        records = try load("seed.json", as: [Item].self)
        delivery = try load("sync-seed.json", as: [Item].self)
        let details = try load("details.json", as: [Detail].self)
        let configuration = try load("remote.json", as: RemoteConfiguration.self)
        server = InboxServer(details: details, configuration: configuration)
        starState = ControlState(Dictionary(uniqueKeysWithValues: details.map { ($0.id, $0.starred) }))
        refresh()
    }

    /// Visible inbox rows in insertion order, including the selected folder and filter.
    @Query private var items: [Item] { visibleItems }
    /// The open detail row remains selected even when archived.
    @Query private var selection: Item? { records.first { $0.id == selectedID } }
    /// Rendered navigation counts, including deliberately stale badge projections.
    @Query private var counts: Counts {
        Counts(total: records.count, unreadByFolder: badges,
               filters: FilterCounts(all: scoped.filter { !$0.archived }.count,
                                     unread: unreadCount, archived: scoped.filter(\.archived).count))
    }
    /// Navigation, appearance, undo toast and synchronization state rendered by the UI.
    @Query private var view: ViewState {
        ViewState(folder: folder, filter: filter, selectedId: selectedID, toast: toast,
                  settingsOpen: settingsOpen, theme: theme, density: density,
                  syncStatus: syncStatus, syncError: nil, syncBatch: syncBatch)
    }
    /// Optimistic local stars, intentionally distinct from cached server detail.
    @Query private var stars: [String: Bool] { starState.value }
    /// Fetch server detail; preserve the last successful value during revalidation.
    @Query(refetch: "refetchDetail") private func itemDetail(id: String) async throws(InboxFailure) -> Detail {
        try await server.detail(id: id)
    }
    /// Render shared server detail with the committed optimistic star overlay.
    @Query(project: itemDetail) private func detailView(_ detail: Detail, id: String) -> Detail {
        var projected = detail
        projected.starred = starState.value[id] ?? detail.starred
        return projected
    }

    /// Open an item and mark it read.
    @Command private func open(id: String) throws {
        try update(id) { $0.unread = false }
        selectedID = id
        refresh()
    }
    /// Mark an item unread without closing the detail pane.
    @Command private func markUnread(id: String) throws {
        try update(id) { $0.unread = true }
        refresh()
    }
    /// Archive from list or detail and offer undo for the latest title.
    @Command private func archive(id: String, from: Source) throws {
        try update(id) { $0.archived = true }
        let item = records.first { $0.id == id }!
        undoQueue.append(id)
        toast = "Archived \(item.title)"
        // Seeded bug: the detail path does not refresh folder badges.
        refresh(badges: from != .detail)
    }
    /// Restore an archived row without clearing its selection.
    @Command private func unarchive(id: String) throws {
        try update(id) { $0.archived = false }
        refresh()
    }
    /// Undo the oldest queued archive, although the toast names the latest one.
    @Command private func undo() throws {
        if !undoQueue.isEmpty {
            let id = undoQueue.removeFirst()
            try update(id) { $0.archived = false }
        }
        toast = nil
        refresh()
    }
    /// Dismiss the archive toast and discard undo history.
    @Command private func dismissToast() {
        toast = nil
        undoQueue.removeAll()
    }
    /// Change folders while preserving the selected filter.
    @Command private func setFolder(folder: Folder) {
        self.folder = folder
        refresh()
    }
    /// Change the visible filter and refresh its counts.
    @Command private func setFilter(filter: Filter) {
        self.filter = filter
        refresh()
    }
    /// Set the rendered light or dark appearance.
    @Command private func setTheme(theme: Theme) { self.theme = theme }
    /// Set comfortable or compact row spacing.
    @Command private func setDensity(density: Density) { self.density = density }
    /// Open or close the settings sheet.
    @Command private func setSettingsOpen(open: Bool) { settingsOpen = open }
    /// Start a tracked delivery batch without blocking the command receipt.
    @Command private func sync() -> TaskRef {
        syncStatus = .syncing
        return task { _ in
            try await Task.sleep(for: .milliseconds(1100))
            self.syncBatch += 1
            self.records += self.delivery.map { item in
                var item = item
                if self.syncBatch > 1 { item.id += "-batch-\(self.syncBatch)" }
                return item
            }
            self.syncStatus = .idle
            // Seeded bug: sync leaves the unread tab count stale until navigation.
            self.refresh(unread: self.filter != .unread)
        }
    }
    /// Optimistically star an item; discard only this overlay when the task settles.
    @Command private func starRemote(id: String, starred: Bool) throws -> TaskRef {
        guard starState.committed[id] != nil else { throw ControlError("ItemNotFound", "No detail for \(id)") }
        return task(key: id, optimistic: starState.patch { $0[id] = starred }) { context in
            try await self.server.star(id: id, starred: starred, idempotencyKey: context.idempotencyKey)
            self.starState.commit { $0[id] = starred }
        }
    }

    /// Conformance probe: task failures that violate the declared RemoteError shape.
    @Command private func probeTaskFailure(mode: ProbeFailureMode) -> TaskRef {
        task { _ in throw ProbeFailure(mode: mode) }
    }
    /// Conformance probe: cached query failures use the same validated error boundary.
    @Query private func probeQueryFailure(mode: ProbeFailureMode) async throws -> Detail {
        throw ProbeFailure(mode: mode)
    }
    /// State-transform overlays and started network attempts for portable conformance.
    @Query private var probeState: ProbeState {
        var result = probe.value
        result.attempts = probeAttempts
        return result
    }
    /// Server cache with an explicitly gated fetch.
    @Query(refetch: "refetchProbeServer") private func probeServer(key: String) async throws -> ProbeRecord {
        try await probes.fetch(key: key)
    }
    /// Render server records plus still-pending local overlays.
    @Query(project: probeServer) private func probeView(_ record: ProbeRecord, key: String) -> ProbeRecord {
        var result = record
        result.values += probe.value.values[key] ?? []
        return result
    }
    /// Resolve a retained task's terminal outcome through a cancellable notification subscription.
    @Query private func probeTaskOutcome(taskId: ProbePositiveInt) async throws -> ProbeTaskOutcome {
        let outcome = try await control.taskOutcome(taskId.value)
        guard let status = ProbeTaskStatus(rawValue: outcome.status) else { preconditionFailure("Task outcome must be terminal") }
        return ProbeTaskOutcome(status: status)
    }
    /// Release one explicitly numbered call, including an outcome queued before call start.
    @Command private func probeRelease(channel: ProbeChannel, key: String, call: ProbePositiveInt, ok: Bool) {
        probes.release(channel: channel, key: key, call: call.value, ok: ok)
    }
    /// Gated keyed save; server persistence optionally lands through a child refetch.
    @Command private func probeSave(key: String, value: String, refetch: Bool) -> TaskRef {
        task(key: key, optimistic: probe.patch { $0.values[key, default: []].append(value) }) { context in
            context.update {
                self.probeAttempts.append(ProbeAttempt(key: key, value: value, idempotencyKey: context.idempotencyKey))
            }
            try await self.probes.save(key: key, value: value, refetch: refetch)
            if refetch {
                context.refetch { self.refetchProbeServer(key: key) }
            } else {
                self.probe.commit { $0.values[key, default: []].append(value) }
            }
        }
    }

    /// One accepted intent refreshes two sources under the same optimistic overlay.
    @Command private func probeSavePair(key: String, otherKey: String, value: String) -> TaskRef {
        task(key: key, optimistic: probe.patch {
            $0.values[key, default: []].append(value)
            $0.values[otherKey, default: []].append(value)
        }) { context in
            context.update {
                self.probeAttempts.append(ProbeAttempt(key: key, value: value, idempotencyKey: context.idempotencyKey))
            }
            try await self.probes.savePair(key: key, otherKey: otherKey, value: value)
            context.refetch { self.refetchProbeServer(key: key) }
            context.refetch { self.refetchProbeServer(key: otherKey) }
        }
    }

    /// Capture every committed frame while synchronously releasing a batch of numbered gates.
    @Command private func probeReleaseBatch(releases: [ProbeRelease], taskIds: [ProbePositiveInt], keys: [String]) -> TaskRef {
        task { _ in
            let capture = ProbeBatchCapture(control: self.control, server: self.probes, taskIds: taskIds.map(\.value), keys: keys)
            return try await capture.run(releases: releases)
        }
    }


    private func update(_ id: String, _ body: (inout Item) -> Void) throws {
        guard let index = records.firstIndex(where: { $0.id == id }) else {
            throw ControlError("CommandFailed", "Item not found: \(id)")
        }
        body(&records[index])
    }
    private var scoped: [Item] { records.filter { folder == .all || $0.folder.rawValue == folder.rawValue } }
    private var visibleItems: [Item] {
        scoped.filter { filter == .archived ? $0.archived : !$0.archived && (filter != .unread || $0.unread) }
    }
    private func refresh(badges: Bool = true, unread: Bool = true) {
        if badges {
            self.badges = FolderBadges(
                work: records.filter { $0.folder == .work && $0.unread && !$0.archived }.count,
                personal: records.filter { $0.folder == .personal && $0.unread && !$0.archived }.count)
        }
        if unread { unreadCount = scoped.filter { $0.unread && !$0.archived }.count }
    }
}
