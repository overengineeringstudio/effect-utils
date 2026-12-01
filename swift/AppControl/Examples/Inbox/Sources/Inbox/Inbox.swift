import AppKit
import SwiftUI
import InboxDomain
import AppControl

#if !INBOX_RENDER_CHECK
@main struct InboxApp: App {
    @State private var model: InboxModel

    init() {
        do { _model = State(initialValue: try InboxModel()) }
        catch { fatalError("Inbox could not load its bundled fixtures: \(error)") }
    }

    var body: some Scene {
        WindowGroup("Inbox") { InboxContent(model: model) }
            .appControl(model)
    }
}
#endif

/// The whole Inbox window. Reads only `model.queries` snapshots and writes only through `model.commands`.
public struct InboxContent: View {
    private let model: InboxModel
    @State private var failure: CommandFailure?

    public init(model: InboxModel) { self.model = model }
    #if INBOX_RENDER_CHECK
    // Test hooks read the exact collections that ItemList passes to List/ItemRow.
    public var renderCheckRowTitles: [String] {
        ItemList(model: model, perform: perform).renderedItems.map(\.title)
    }
    public var renderCheckRowIDs: [String] {
        ItemList(model: model, perform: perform).renderedItems.map(\.id)
    }
    public var renderCheckStars: [String: Bool] {
        ItemList(model: model, perform: perform).renderedStars
    }
    /// The exact projected snapshot DetailPane passes to ItemDetail.
    public var renderCheckDetail: Snapshot<AsyncValue<Detail>>? {
        DetailPane(model: model, perform: perform).renderedDetail
    }
    #endif

    public var body: some View {
        let view = model.queries.view.value
        NavigationSplitView {
            Sidebar(model: model, perform: perform)
                .navigationSplitViewColumnWidth(min: 180, ideal: 200, max: 260)
        } content: {
            ItemList(model: model, perform: perform)
                .navigationSplitViewColumnWidth(min: 300, ideal: 360)
        } detail: {
            DetailPane(model: model, perform: perform)
        }
        .overlay(alignment: .top) {
            if let failure {
                FailureBanner(failure: failure) { self.failure = nil }
                    .padding(.top, 10)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .overlay(alignment: .bottom) {
            if let toast = view.toast {
                ToastBar(message: toast, model: model, perform: perform)
                    .padding(.bottom, 14)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.easeOut(duration: 0.15), value: view.toast)
        .animation(.easeOut(duration: 0.15), value: failure?.id)
        .sheet(isPresented: Binding(
            get: { model.queries.view.value.settingsOpen },
            set: { open in
                guard open != model.queries.view.value.settingsOpen else { return }
                perform { _ = try model.commands.setSettingsOpen(open: open) }
            }
        )) {
            SettingsSheet(model: model, perform: perform)
        }
        .environment(\.defaultMinListRowHeight, view.density == .compact ? 22 : 30)
        .controlSize(view.density == .compact ? .small : .regular)
        .preferredColorScheme(view.theme == .dark ? .dark : .light)
        .frame(minWidth: 900, minHeight: 560)
    }

    /// Runs one typed command; a thrown error becomes a visible banner instead of disappearing.
    private func perform(_ command: () throws -> Void) {
        do {
            try command()
            failure = nil
        } catch {
            failure = CommandFailure(error)
        }
    }
}

typealias Perform = @MainActor (_ command: () throws -> Void) -> Void

struct CommandFailure: Identifiable {
    let id = UUID()
    let tag: String
    let message: String

    init(_ error: any Error) {
        if let control = error as? ControlError {
            tag = control.tag
            message = control.message
        } else {
            tag = "Error"
            message = String(describing: error)
        }
    }
}

// MARK: - Sidebar

private struct Sidebar: View {
    let model: InboxModel
    let perform: Perform

    var body: some View {
        let counts = model.queries.counts.value
        List(selection: Binding<Folder?>(
            get: { model.queries.view.value.folder },
            set: { folder in
                guard let folder, folder != model.queries.view.value.folder else { return }
                perform { _ = try model.commands.setFolder(folder: folder) }
            }
        )) {
            Section("Folders") {
                ForEach([Folder.all, .work, .personal], id: \.self) { folder in
                    Label {
                        HStack {
                            Text(folder.displayName)
                            Spacer(minLength: 4)
                            if let unread = folder.unreadBadge(counts.unreadByFolder) {
                                UnreadBadge(count: unread, identifier: "badge.\(folder.identifier)")
                            }
                        }
                    } icon: {
                        Image(systemName: folder.symbol)
                    }
                    .tag(folder)
                }
            }
        }
        .listStyle(.sidebar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            SyncFooter(model: model, total: counts.total, perform: perform)
        }
    }
}

private struct UnreadBadge: View {
    let count: Int
    let identifier: String

    var body: some View {
        Text(count, format: .number)
            .font(.caption.weight(.medium))
            .monospacedDigit()
            .foregroundStyle(.secondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Capsule().fill(Color.secondary.opacity(0.15)))
            .accessibilityLabel("\(count) unread")
            .accessibilityIdentifier(identifier)
    }
}

private struct SyncFooter: View {
    let model: InboxModel
    let total: Int
    let perform: Perform

    var body: some View {
        let snapshot = model.queries.view
        let view = snapshot.value
        VStack(alignment: .leading, spacing: 6) {
            Divider()
            HStack(spacing: 6) {
                switch view.syncStatus {
                case .syncing:
                    ProgressView().controlSize(.small)
                    Text("Syncing…").foregroundStyle(.secondary)
                case .idle, .error:
                    Button {
                        perform { _ = try model.commands.sync() }
                    } label: {
                        Label("Sync", systemImage: "arrow.triangle.2.circlepath")
                    }
                    .keyboardShortcut("r", modifiers: [.command, .shift])
                    .help("Fetch new items from the server")
                }
                Spacer()
                Button {
                    perform { _ = try model.commands.setSettingsOpen(open: true) }
                } label: {
                    Image(systemName: "gearshape")
                }
                .buttonStyle(.borderless)
                .keyboardShortcut(",", modifiers: .command)
                .help("Settings")
                .accessibilityLabel("Settings")
            }
            if view.syncStatus == .error {
                Label(view.syncError ?? "Sync failed", systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("sync.error")
            }
            Text("\(total) items · batch \(view.syncBatch) · rev \(snapshot.revision)")
                .font(.caption2)
                .monospacedDigit()
                .foregroundStyle(.tertiary)
                .accessibilityIdentifier("revision")
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 10)
        .buttonStyle(.borderless)
    }
}

// MARK: - Item list

private struct ItemList: View {
    let model: InboxModel
    let perform: Perform
    var renderedItems: [Item] { model.queries.items.value }
    var renderedStars: [String: Bool] { model.queries.stars.value }

    var body: some View {
        let view = model.queries.view.value
        let items = renderedItems
        let filters = model.queries.counts.value.filters
        let stars = renderedStars
        VStack(spacing: 0) {
            Picker("Filter", selection: Binding<Filter>(
                get: { model.queries.view.value.filter },
                set: { filter in
                    guard filter != model.queries.view.value.filter else { return }
                    perform { _ = try model.commands.setFilter(filter: filter) }
                }
            )) {
                Text("All \(filters.all)").tag(Filter.all)
                Text("Unread \(filters.unread)").tag(Filter.unread)
                Text("Archived \(filters.archived)").tag(Filter.archived)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .monospacedDigit()
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .accessibilityIdentifier("filter")
            Divider()
            if items.isEmpty {
                ContentUnavailableView(
                    view.filter.emptyTitle,
                    systemImage: "tray",
                    description: Text("Nothing in \(view.folder.displayName).")
                )
                .frame(maxHeight: .infinity)
            } else {
                List(items, selection: Binding<String?>(
                    get: { model.queries.view.value.selectedId },
                    set: { id in
                        guard let id else { return }
                        perform { _ = try model.commands.open(id: id) }
                    }
                )) { item in
                    ItemRow(
                        item: item,
                        starred: stars[item.id] ?? false,
                        compact: view.density == .compact,
                        model: model,
                        perform: perform
                    )
                }
                .listStyle(.inset)
            }
        }
        .navigationTitle(view.folder.displayName)
    }
}

private struct ItemRow: View {
    let item: Item
    let starred: Bool
    let compact: Bool
    let model: InboxModel
    let perform: Perform

    var body: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(item.unread ? Color.accentColor : Color.clear)
                .frame(width: 7, height: 7)
                .accessibilityLabel("Unread")
                .accessibilityHidden(!item.unread)
            VStack(alignment: .leading, spacing: 1) {
                Text(item.title)
                    .fontWeight(item.unread ? .semibold : .regular)
                    .lineLimit(1)
                    .accessibilityIdentifier("row.\(item.id)")
                if !compact {
                    Text("\(item.folder.displayName) · \(item.createdAt.displayDate)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            if starred {
                Image(systemName: "star.fill")
                    .foregroundStyle(.yellow)
                    .accessibilityLabel("Starred")
            }
            Button {
                perform {
                    if item.archived { _ = try model.commands.unarchive(id: item.id) }
                    else { _ = try model.commands.archive(id: item.id, from: .list) }
                }
            } label: {
                Image(systemName: item.archived ? "tray.and.arrow.up" : "archivebox")
            }
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
            .help(item.archived ? "Unarchive" : "Archive")
            .accessibilityLabel(item.archived ? "Unarchive \(item.title)" : "Archive \(item.title)")
        }
        .padding(.vertical, compact ? 0 : 3)
        .contextMenu {
            Button("Open") { perform { _ = try model.commands.open(id: item.id) } }
            Button("Mark Unread") { perform { _ = try model.commands.markUnread(id: item.id) } }
            Divider()
            if item.archived {
                Button("Unarchive") { perform { _ = try model.commands.unarchive(id: item.id) } }
            } else {
                Button("Archive") { perform { _ = try model.commands.archive(id: item.id, from: .list) } }
            }
        }
    }
}

// MARK: - Detail

private struct DetailPane: View {
    let model: InboxModel
    let perform: Perform

    /// The projected `detailView` handle the pane renders. Raw `itemDetail` stays a diagnostic query only.
    func detail(for item: Item) -> Snapshot<AsyncValue<Detail>> {
        model.queries.detailView(id: item.id)
    }
    /// Exactly the async detail input `body` passes to `ItemDetail`; nil when nothing is selected.
    var renderedDetail: Snapshot<AsyncValue<Detail>>? {
        model.queries.selection.value.map(detail(for:))
    }

    var body: some View {
        if let item = model.queries.selection.value {
            ItemDetail(item: item, detail: detail(for: item), model: model, perform: perform)
        } else {
            ContentUnavailableView(
                "No Selection",
                systemImage: "envelope",
                description: Text("Select an item to read it.")
            )
        }
    }
}

private struct ItemDetail: View {
    let item: Item
    let detail: Snapshot<AsyncValue<Detail>>
    let model: InboxModel
    let perform: Perform

    var body: some View {
        // Star state comes only from the projected detail; it is unknown until a value has loaded.
        let starred = detail.value.previous?.starred
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(item.title)
                        .font(.title2.weight(.semibold))
                        .textSelection(.enabled)
                        .accessibilityIdentifier("detail.title")
                    HStack(spacing: 6) {
                        Label(item.folder.displayName, systemImage: item.folder.symbol)
                        Text("·")
                        Text(item.createdAt.displayDate)
                        if item.unread { Tag(text: "Unread", tint: .accentColor) }
                        if item.archived { Tag(text: "Archived", tint: .secondary) }
                    }
                    .font(.callout)
                    .foregroundStyle(.secondary)
                }
                HStack(spacing: 8) {
                    Button {
                        perform { _ = try model.commands.markUnread(id: item.id) }
                    } label: {
                        Label("Mark Unread", systemImage: "envelope.badge")
                    }
                    .keyboardShortcut("u", modifiers: [.command, .shift])
                    Button {
                        perform {
                            if item.archived { _ = try model.commands.unarchive(id: item.id) }
                            else { _ = try model.commands.archive(id: item.id, from: .detail) }
                        }
                    } label: {
                        Label(item.archived ? "Unarchive" : "Archive",
                              systemImage: item.archived ? "tray.and.arrow.up" : "archivebox")
                    }
                    .keyboardShortcut(.delete, modifiers: .command)
                    Button {
                        guard let starred else { return }
                        perform { _ = try model.commands.starRemote(id: item.id, starred: !starred) }
                    } label: {
                        Label(starred == true ? "Starred" : "Star", systemImage: starred == true ? "star.fill" : "star")
                    }
                    .disabled(starred == nil)
                    .help(starred == nil ? "Available once the detail has loaded"
                          : starred == true ? "Unstar on the server" : "Star on the server")
                    .accessibilityIdentifier("detail.star")
                }
                Divider()
                DetailSection(detail: detail) {
                    perform { _ = try model.commands.refetchDetail(id: item.id) }
                }
            }
            .padding(20)
            .frame(maxWidth: 640, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Renders every `AsyncValue` state of the projected detail, keeping stale values visible while revalidating.
private struct DetailSection: View {
    let detail: Snapshot<AsyncValue<Detail>>
    let refetch: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text("Detail").font(.headline)
                status
                Spacer()
                Button(action: refetch) {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
                .buttonStyle(.borderless)
                .keyboardShortcut("r", modifiers: .command)
                .help("Refetch this detail from the server")
            }
            switch detail.value {
            case .loading(previous: nil, error: _):
                Color.clear.frame(height: 44)
            case .loading(previous: let previous?, error: _):
                DetailBody(detail: previous, stale: true)
            case .success(let value):
                DetailBody(detail: value, stale: false)
            case .failure(let error, previous: let previous):
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(error.tag).font(.callout.weight(.semibold))
                        Text(error.message).font(.callout).textSelection(.enabled)
                    }
                    Spacer()
                    Button("Retry", action: refetch)
                }
                .padding(10)
                .background(RoundedRectangle(cornerRadius: 8).fill(Color.red.opacity(0.08)))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.red.opacity(0.3)))
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("detail.error")
                if let previous {
                    DetailBody(detail: previous, stale: true)
                }
            }
        }
    }

    @ViewBuilder private var status: some View {
        switch detail.value {
        case .loading(previous: nil, error: _):
            ProgressView().controlSize(.mini)
            StatusText(text: "Loading…")
        case .loading(previous: _?, error: _):
            ProgressView().controlSize(.mini)
            StatusText(text: "Refreshing · showing cached")
        case .success:
            StatusText(text: "Up to date")
        case .failure(_, previous: let previous):
            StatusText(text: previous == nil ? "Failed" : "Failed · showing cached")
        }
    }
}

private struct StatusText: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(.secondary)
            .accessibilityIdentifier("detail.status")
    }
}

private struct DetailBody: View {
    let detail: Detail
    let stale: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(detail.body)
                .textSelection(.enabled)
                .accessibilityIdentifier("detail.body")
            HStack(spacing: 6) {
                Label(detail.starred ? "Starred" : "Not starred",
                      systemImage: detail.starred ? "star.fill" : "star")
                    .accessibilityIdentifier("detail.starred")
                if stale { Tag(text: "Stale", tint: .orange) }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        }
        .opacity(stale ? 0.6 : 1)
    }
}

private struct Tag: View {
    let text: String
    let tint: Color

    var body: some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(tint)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Capsule().fill(tint.opacity(0.12)))
    }
}

// MARK: - Floating layers

private struct ToastBar: View {
    let message: String
    let model: InboxModel
    let perform: Perform

    var body: some View {
        HStack(spacing: 12) {
            Text(message)
                .lineLimit(1)
                .accessibilityIdentifier("toast")
            Button("Undo") { perform { _ = try model.commands.undo() } }
                .keyboardShortcut("z", modifiers: .command)
            Button {
                perform { _ = try model.commands.dismissToast() }
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(.borderless)
            .keyboardShortcut(.escape, modifiers: [])
            .accessibilityLabel("Dismiss")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .floatingSurface()
    }
}

private struct FailureBanner: View {
    let failure: CommandFailure
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "exclamationmark.octagon.fill").foregroundStyle(.red)
            Text("Command failed: \(failure.tag)").fontWeight(.semibold)
            Text(failure.message).lineLimit(2).textSelection(.enabled)
            Button(action: dismiss) { Image(systemName: "xmark") }
                .buttonStyle(.borderless)
                .accessibilityLabel("Dismiss error")
        }
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .floatingSurface()
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("command.error")
    }
}

private extension View {
    /// Solid surface (not a material) so offscreen bitmap capture renders it faithfully in both themes.
    func floatingSurface() -> some View {
        background(RoundedRectangle(cornerRadius: 10).fill(Color(nsColor: .windowBackgroundColor)))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color(nsColor: .separatorColor)))
            .shadow(color: .black.opacity(0.15), radius: 8, y: 3)
    }
}

// MARK: - Settings

private struct SettingsSheet: View {
    let model: InboxModel
    let perform: Perform

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Settings").font(.headline)
            Form {
                Picker("Theme", selection: Binding<Theme>(
                    get: { model.queries.view.value.theme },
                    set: { theme in perform { _ = try model.commands.setTheme(theme: theme) } }
                )) {
                    Text("Light").tag(Theme.light)
                    Text("Dark").tag(Theme.dark)
                }
                Picker("Density", selection: Binding<Density>(
                    get: { model.queries.view.value.density },
                    set: { density in perform { _ = try model.commands.setDensity(density: density) } }
                )) {
                    Text("Comfortable").tag(Density.comfortable)
                    Text("Compact").tag(Density.compact)
                }
            }
            .pickerStyle(.segmented)
            HStack {
                Spacer()
                Button("Done") { perform { _ = try model.commands.setSettingsOpen(open: false) } }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 340)
    }
}

// MARK: - Presentation helpers

private extension Folder {
    var displayName: String {
        switch self {
        case .all: "All"
        case .work: "Work"
        case .personal: "Personal"
        }
    }

    var identifier: String {
        switch self {
        case .all: "all"
        case .work: "work"
        case .personal: "personal"
        }
    }

    var symbol: String {
        switch self {
        case .all: "tray.2"
        case .work: "briefcase"
        case .personal: "person"
        }
    }

    func unreadBadge(_ badges: FolderBadges) -> Int? {
        switch self {
        case .all: nil
        case .work: badges.work
        case .personal: badges.personal
        }
    }
}

private extension ItemFolder {
    var displayName: String {
        switch self {
        case .work: "Work"
        case .personal: "Personal"
        }
    }

    var symbol: String {
        switch self {
        case .work: "briefcase"
        case .personal: "person"
        }
    }
}

private extension Filter {
    var emptyTitle: String {
        switch self {
        case .all: "No Items"
        case .unread: "No Unread Items"
        case .archived: "No Archived Items"
        }
    }
}

private extension String {
    /// Formats the ISO UTC `createdAt`; shows the raw value if it is not ISO 8601.
    var displayDate: String {
        guard let date = try? Date(self, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)) else { return self }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}
