import Foundation
import AppControl

@ControlSchema public enum ProbeChannel: String, Codable { case save, fetch }
@ControlSchema public struct ProbeAttempt {
    public let key: String
    public let value: String
    public let idempotencyKey: String
}
@ControlSchema public struct ProbeState {
    public var values: [String: [String]] = [:]
    public var attempts: [ProbeAttempt] = []
}
@ControlSchema public struct ProbeRecord {
    public let key: String
    public var values: [String]
}

/// Schema-backed positive integer used by task IDs and numbered gate calls.
public struct ProbePositiveInt: ControlSchemaValue {
    public let value: Int
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        value = try container.decode(Int.self)
        guard value > 0 else { throw DecodingError.dataCorruptedError(in: container, debugDescription: "Expected a positive integer") }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(value)
    }
    public static var controlSchema: JSON { .object(["type": .string("integer"), "minimum": .number(1)]) }
}
@ControlSchema public enum ProbeTaskStatus: String, Codable { case done, failed }
@ControlSchema public struct ProbeTaskOutcome {
    public let status: ProbeTaskStatus
}
@ControlSchema public struct ProbeRelease {
    public let channel: ProbeChannel
    public let key: String
    public let call: ProbePositiveInt
    public let ok: Bool
}

/// Numbered gates retain call identity even if a superseded fetch is cancelled.
@MainActor final class ProbeServer {
    private struct Target: Hashable { let channel: ProbeChannel; let key: String }
    private struct Gate: Hashable { let target: Target; let call: Int }
    private var calls: [Target: Int] = [:]
    private var outcomes: [Gate: Bool] = [:]
    private var waiters: [Gate: CheckedContinuation<Bool, Never>] = [:]
    private var records: [String: [String]] = [:]

    func release(channel: ProbeChannel, key: String, call: Int, ok: Bool) {
        let gate = Gate(target: Target(channel: channel, key: key), call: call)
        if let waiter = waiters.removeValue(forKey: gate) { waiter.resume(returning: ok) }
        else { outcomes[gate] = ok }
    }
    private func pass(channel: ProbeChannel, key: String) async throws {
        let target = Target(channel: channel, key: key)
        let call = (calls[target] ?? 0) + 1
        calls[target] = call
        let gate = Gate(target: target, call: call)
        try Task.checkCancellation()
        let ok = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                if let outcome = outcomes.removeValue(forKey: gate) { continuation.resume(returning: outcome) }
                else { waiters[gate] = continuation }
            }
        } onCancel: {
            Task { @MainActor in self.waiters.removeValue(forKey: gate)?.resume(returning: false) }
        }
        try Task.checkCancellation()
        if !ok { throw InboxFailure(_tag: "RemoteRejected", message: "Probe \(channel.rawValue) rejected for \(key)", id: key) }
    }
    func save(key: String, value: String, refetch: Bool) async throws {
        try await pass(channel: .save, key: key)
        if refetch { records[key, default: []].append(value) }
    }
    func savePair(key: String, otherKey: String, value: String) async throws {
        try await pass(channel: .save, key: key)
        records[key, default: []].append(value)
        records[otherKey, default: []].append(value)
    }
    func fetch(key: String) async throws -> ProbeRecord {
        let snapshot = records[key] ?? []
        try await pass(channel: .fetch, key: key)
        return ProbeRecord(key: key, values: snapshot)
    }
}

/// A passive observer captures transient revisions on the committing actor, not after an async hop.
@MainActor final class ProbeBatchCapture {
    private let control: AppControl
    private let server: ProbeServer
    private let taskIds: [Int]
    private let selections: JSON
    private var observation: UUID?
    private var continuation: CheckedContinuation<[JSON], any Error>?
    private var frames: [JSON] = []

    init(control: AppControl, server: ProbeServer, taskIds: [Int], keys: [String]) {
        self.control = control
        self.server = server
        self.taskIds = taskIds
        selections = .array(keys.map { .object(["name": .string("probeView"), "input": .object(["key": .string($0)])]) })
    }
    func run(releases: [ProbeRelease]) async throws -> [JSON] {
        try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { continuation in
                self.continuation = continuation
                do {
                    let subscription = try control.observeSnapshots(selections) { [weak self] result in self?.record(result) }
                    observation = subscription.id
                    frames.append(subscription.initial)
                    for release in releases { server.release(channel: release.channel, key: release.key, call: release.call.value, ok: release.ok) }
                    checkTerminal()
                } catch { complete(.failure(error)) }
            }
        } onCancel: {
            Task { @MainActor in self.complete(.failure(CancellationError())) }
        }
    }
    private func record(_ result: Result<JSON, ControlError>) {
        switch result {
        case .success(let frame): frames.append(frame); checkTerminal()
        case .failure(let error): complete(.failure(error))
        }
    }
    private func checkTerminal() {
        for id in taskIds {
            guard let task = control.tasks.value.first(where: { $0.id == id }) else {
                complete(.failure(ControlError("UnknownTask", "No retained task \(id)")))
                return
            }
            if task.status == "pending" { return }
        }
        complete(.success(frames))
    }
    private func complete(_ result: Result<[JSON], any Error>) {
        guard let continuation else { return }
        self.continuation = nil
        if let observation { control.removeSnapshotObserver(observation) }
        observation = nil
        continuation.resume(with: result)
    }
}
