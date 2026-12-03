import Foundation
import AppControl

@ControlSchema public enum Folder: String, Codable, CaseIterable { case all, work, personal }
@ControlSchema public enum ItemFolder: String, Codable, CaseIterable { case work, personal }
@ControlSchema public enum Filter: String, Codable, CaseIterable { case all, unread, archived }
@ControlSchema public enum Theme: String, Codable, CaseIterable { case light, dark }
@ControlSchema public enum Density: String, Codable, CaseIterable { case comfortable, compact }
@ControlSchema public enum Source: String, Codable, CaseIterable { case list, detail }
@ControlSchema public enum SyncStatus: String, Codable, CaseIterable { case idle, syncing, error }

@ControlSchema public struct Item: Codable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var folder: ItemFolder
    public var unread: Bool
    public var archived: Bool
    public var createdAt: String
}

@ControlSchema public struct FolderBadges: Codable, Sendable {
    public var work: Int
    public var personal: Int
}
@ControlSchema public struct FilterCounts: Codable, Sendable {
    public var all: Int
    public var unread: Int
    public var archived: Int
}
@ControlSchema public struct Counts: Codable, Sendable {
    public var total: Int
    public var unreadByFolder: FolderBadges
    public var filters: FilterCounts
}
@ControlSchema public struct ViewState: Codable, Sendable {
    public var folder: Folder
    public var filter: Filter
    public var selectedId: String?
    public var toast: String?
    public var settingsOpen: Bool
    public var theme: Theme
    public var density: Density
    public var syncStatus: SyncStatus
    public var syncError: String?
    public var syncBatch: Int
}
@ControlSchema public struct Detail: Codable, Sendable, Equatable {
    public var id: String
    public var body: String
    public var starred: Bool
}

struct RemoteConfiguration: Decodable {
    let latencyMs: Int
    let starFailureId: String
    let starFailure: ControlError
}

public struct InboxFailure: ControlFailure {
    public let _tag: String
    public let message: String
    public let id: String
    public var tag: String { _tag }
    public static var controlSchema: JSON {
        Schema.object([
            "_tag": .object(["type": .string("string"), "enum": .array(["ItemNotFound", "RemoteRejected"].map(JSON.string))]),
            "message": String.controlSchema,
            "id": String.controlSchema,
        ])
    }
}

@ControlSchema public enum ProbeFailureMode: String, Codable {
    case undeclared
    case invalidData = "invalid-data"
}

/// Deliberately violates the declared InboxFailure contract for conformance probes.
@ControlSchema struct ProbeFailure: ControlFailure {
    let _tag: String
    let message: String
    let id: Int?
    var tag: String { _tag }

    init(mode: ProbeFailureMode) {
        _tag = mode == .undeclared ? "ProbeUndeclared" : "RemoteRejected"
        message = mode == .undeclared ? "Probe undeclared failure" : "Probe invalid data"
        id = mode == .undeclared ? nil : 404
    }
}

/// The fixture-backed server is independent from the local optimistic view model.
@MainActor final class InboxServer {
    private var details: [String: Detail]
    private let configuration: RemoteConfiguration
    private var appliedKeys: [String: (id: String, starred: Bool)] = [:]

    init(details: [Detail], configuration: RemoteConfiguration) {
        self.details = Dictionary(uniqueKeysWithValues: details.map { ($0.id, $0) })
        self.configuration = configuration
    }
    func detail(id: String) async throws(InboxFailure) -> Detail {
        do { try await Task.sleep(for: .milliseconds(configuration.latencyMs)) }
        catch { throw InboxFailure(_tag: "Cancelled", message: "Fetch cancelled", id: id) }
        guard let detail = details[id] else { throw InboxFailure(_tag: "ItemNotFound", message: "No detail for \(id)", id: id) }
        return detail
    }
    func star(id: String, starred: Bool, idempotencyKey: String) async throws(InboxFailure) {
        if let prior = appliedKeys[idempotencyKey] {
            guard prior.id == id, prior.starred == starred else {
                throw InboxFailure(_tag: "IdempotencyConflict", message: "Key belongs to another intent", id: id)
            }
            return
        }
        do { try await Task.sleep(for: .milliseconds(configuration.latencyMs)) }
        catch { throw InboxFailure(_tag: "Cancelled", message: "Mutation cancelled", id: id) }
        if id == configuration.starFailureId { throw InboxFailure(_tag: configuration.starFailure.tag, message: configuration.starFailure.message, id: id) }
        guard var detail = details[id] else { throw InboxFailure(_tag: "ItemNotFound", message: "No detail for \(id)", id: id) }
        detail.starred = starred
        details[id] = detail
        appliedKeys[idempotencyKey] = (id, starred)
    }
}
