import Foundation
import Observation

@MainActor public protocol ControlModel: AnyObject {
    var control: AppControl { get }
}

@MainActor private protocol AnyQuery: AnyObject {
    func refresh()
    func json() throws -> JSON
}
@MainActor private final class Query<Value: ControlSchemaValue>: AnyQuery {
    let read: @MainActor () -> Value
    var value: Value
    init(read: @escaping @MainActor () -> Value) { self.read = read; value = read() }
    func refresh() { value = read() }
    func json() throws -> JSON { try JSON.encode(value) }
}
@MainActor private protocol AnyCommand {
    var errorSchema: JSON? { get }
    func invokeJSON(_ input: JSON) throws -> JSON
}
@MainActor private final class Command<Input: ControlSchemaValue, Output: ControlSchemaValue>: AnyCommand {
    let run: @MainActor (Input) throws -> Output
    let errorSchema: JSON?
    init(error: JSON?, run: @escaping @MainActor (Input) throws -> Output) { errorSchema = error; self.run = run }
    func invokeJSON(_ input: JSON) throws -> JSON { try JSON.encode(run(input.decode(Input.self))) }
}

@MainActor private protocol AnyParameterizedQuery: AnyObject {
    func json(_ input: JSON, runtime: AppControl) throws -> JSON
}
/// An uncached projection: source handles own caches, this closure reads one committed frame.
@MainActor private final class ProjectedQuery<Input: ControlSchemaValue, Value: ControlSchemaValue>: AnyParameterizedQuery {
    let read: @MainActor (Input) -> Value
    init(read: @escaping @MainActor (Input) -> Value) { self.read = read }
    func json(_ input: JSON, runtime: AppControl) throws -> JSON {
        try JSON.encode(read(input.decode(Input.self)))
    }
}

@MainActor private final class AsyncQuery<Input: ControlSchemaValue, Value: ControlSchemaValue>: AnyParameterizedQuery {
    struct Entry {
        var value: AsyncValue<Value>
        var pending: TaskRef?
        let generation: UUID
        var loader: Task<Value, any Error>?
        var staged: Value?
    }
    let name: String
    let load: @MainActor (Input) async throws -> Value
    let errorSchema: JSON?
    var entries: [Data: Entry] = [:]
    init(name: String, error: JSON?, load: @escaping @MainActor (Input) async throws -> Value) { self.name = name; errorSchema = error; self.load = load }

    func encodedInput(_ input: Input) -> (value: JSON, key: Data) {
        do {
            let value = try JSON.encode(input)
            return (value, try value.canonicalData())
        } catch { preconditionFailure("ControlSchemaValue must encode its declared input: \(error)") }
    }
    func read(_ input: Input, runtime: AppControl) -> AsyncValue<Value> {
        let key = encodedInput(input).key
        if let entry = entries[key] { return entry.value }
        _ = refetch(input, runtime: runtime, explicit: false)
        return entries[key]!.value
    }
    func refetch(_ input: Input, runtime: AppControl, explicit: Bool = true) -> TaskRef {
        let encoded = encodedInput(input)
        let key = encoded.key
        if !explicit, let pending = entries[key]?.pending { return pending }
        let superseded = entries[key]
        let generation = UUID()
        let previous = entries[key]?.value.previous
        let previousError: ControlError?
        if case .failure(let error, _) = entries[key]?.value { previousError = error }
        else if case .loading(_, let error) = entries[key]?.value { previousError = error }
        else { previousError = nil }
        let task = runtime.task("\(name).fetch", errors: errorSchema, onSuccess: { [self, weak runtime] in
            guard let runtime, entries[key]?.generation == generation else { return }
            guard let id = entries[key]?.pending?.id else { preconditionFailure("Fetch lost its pending task") }
            guard let value = entries[key]?.staged else { preconditionFailure("Fetch completed without a staged result") }
            entries[key]?.staged = nil
            entries[key]?.loader = nil
            runtime.stageFetchPublication(id) { [self] in
                guard var current = entries[key] else { return }
                if current.generation == generation {
                    entries[key] = Entry(value: .success(value), pending: nil, generation: generation)
                } else {
                    current.value = .loading(previous: value, error: nil)
                    entries[key] = current
                }
            }
        }, onFailure: { [self, weak runtime] failure in
            guard let runtime, entries[key]?.generation == generation else { return }
            guard let id = entries[key]?.pending?.id else { preconditionFailure("Failed fetch lost its pending task") }
            runtime.stageFetchPublication(id) { [self] in
                guard var current = entries[key] else { return }
                let previous = current.value.previous
                if current.generation == generation {
                    entries[key] = Entry(value: .failure(failure, previous: previous), pending: nil, generation: generation)
                } else {
                    current.value = .loading(previous: previous, error: failure)
                    entries[key] = current
                }
            }
        }) { [self] _ in
            let loader = Task {
                let value = try await self.load(input)
                try Task.checkCancellation()
                return value
            }
            entries[key]?.loader = loader
            let value = try await withTaskCancellationHandler { try await loader.value } onCancel: { loader.cancel() }
            try Task.checkCancellation()
            guard entries[key]?.generation == generation else { return }
            entries[key]?.staged = value
        }
        runtime.recordInput(encoded.value, for: task)
        entries[key] = Entry(value: .loading(previous: previous, error: previousError), pending: task, generation: generation)
        if let prior = superseded?.pending {
            runtime.replaceFetch(prior, with: task)
            superseded?.loader?.cancel()
        }
        return task
    }
    func json(_ input: JSON, runtime: AppControl) throws -> JSON {
        try JSON.encode(read(input.decode(Input.self), runtime: runtime))
    }
}

@MainActor @Observable public final class AppControl {
    public private(set) var revision = 0
    @ObservationIgnored private var queries: [String: any AnyQuery] = [:]
    @ObservationIgnored private var parameterizedQueries: [String: any AnyParameterizedQuery] = [:]
    @ObservationIgnored private var operations: [Operation] = []
    @ObservationIgnored private var commands: [String: any AnyCommand] = [:]
    @ObservationIgnored private var inCommand = false
    @ObservationIgnored private var currentCommand: String?
    @ObservationIgnored private var currentInput: (() throws -> JSON)?
    @ObservationIgnored private var currentInputData: Data?
    @ObservationIgnored private var currentInputValue: JSON?
    @ObservationIgnored private var taskRecords: [ControlTask] = []
    @ObservationIgnored private var recordIndices: [Int: Int] = [:]
    @ObservationIgnored private var nextTaskID = 0
    @ObservationIgnored private var recentSettled: [Int] = []
    @ObservationIgnored private var childTasks: [Int: Set<Int>] = [:]
    @ObservationIgnored private var taskParents: [Int: Set<Int>] = [:]
    @ObservationIgnored private var failedChildren: Set<Int> = []
    @ObservationIgnored private var outcomeWaiters: [Int: [UUID: CheckedContinuation<ControlTask, any Error>]] = [:]
    @ObservationIgnored private var overlayHolds: [Int: Job] = [:]
    @ObservationIgnored private var activeOverlays: Set<Int> = []
    @ObservationIgnored private var completedChildren: Set<Int> = []
    @ObservationIgnored private var fetchPredecessors: [Int: Int] = [:]
    @ObservationIgnored private var fetchPublications: [Int: @MainActor () -> Void] = [:]
    @ObservationIgnored private var flights: [String: [String: Flight]] = [:]
    @ObservationIgnored private var polls: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var pendingJobs: [Int: Job] = [:]
    @ObservationIgnored private var externalIdle: @MainActor () -> Bool = { true }
    @ObservationIgnored private var supervisor: Task<Void, Never>?
    @ObservationIgnored private var continuation: AsyncStream<Job>.Continuation?
    @ObservationIgnored private var subscriptions: [String: (String, JSON)] = [:]
    @ObservationIgnored private var snapshotObservers: [UUID: @MainActor () -> Void] = [:]
    @ObservationIgnored private var logs: [JSON] = []
    @ObservationIgnored private var logSequence = 0
    @ObservationIgnored private var transport: ControlTransport?
    public let app: String
    public let defaultErrorSchema: JSON?

    private struct Flight {
        let reference: TaskRef
        let input: Data
        let idempotencyKey: String
    }

    private struct Operation {
        let name: String
        let kind: String
        let description: String
        let input: JSON
        let output: JSON
        let noInput: Bool
        var json: JSON {
            .object(["name": .string(name), "kind": .string(kind), "effect": .string(kind == "query" ? "read" : "write"),
                     "description": .string(description), "input": Schema.document(input), "output": Schema.document(output),
                     "examples": .array([.object(["input": Schema.example(input)])])])
        }
    }
    private struct Job: Sendable {
        let id: Int
        let name: String
        let key: String?
        let context: ControlTaskContext
        let overlayID: UUID?
        let optimistic: OptimisticPatch?
        let errorSchema: JSON?
        let work: @MainActor @Sendable (ControlTaskContext) async throws -> JSON
        let rollback: @MainActor @Sendable () -> Void
        let onFailure: @MainActor @Sendable (ControlError) -> Void
        let onSuccess: @MainActor @Sendable () -> Void
        let predecessor: AsyncStream<Void>?
        let settlement: AsyncStream<Void>?
        let settle: AsyncStream<Void>.Continuation?
    }
    public var tasks: Snapshot<[ControlTask]> { Snapshot(value: taskRecords, revision: revision) }
    public func latestTask(command: String, key: String? = nil) -> ControlTask? {
        taskRecords.last { $0.name == command && $0.key == key }
    }

    /// Subscribe to one terminal outcome. Cancellation unregisters the observer.
    public func taskOutcome(_ id: Int) async throws -> ControlTask {
        guard let index = recordIndices[id] else { throw ControlError("UnknownTask", "No task \(id)") }
        if taskRecords[index].status != "pending" { return taskRecords[index] }
        let token = UUID()
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { outcomeWaiters[id, default: [:]][token] = $0 }
        } onCancel: {
            Task { @MainActor in
                self.outcomeWaiters[id]?.removeValue(forKey: token)?.resume(throwing: CancellationError())
                if self.outcomeWaiters[id]?.isEmpty == true { self.outcomeWaiters[id] = nil }
            }
        }
    }

    public init(app: String, errors: JSON? = nil) {
        self.app = app
        defaultErrorSchema = errors
        registerQuery("tasks", description: "Tracked task outcomes by command and key.") { [unowned self] in self.taskRecords }
    }

    public func registerQuery<Value: ControlSchemaValue>(_ name: String, description: String, errors: JSON? = nil, read: @escaping @MainActor () -> Value) {
        register(name, kind: "query", description: description, input: EmptyInput.controlSchema, output: Self.envelope(Value.schema(errors: errors ?? defaultErrorSchema), command: false), noInput: true)
        queries[name] = Query(read: read)
    }
    public func registerAsyncQuery<Input: ControlSchemaValue, Value: ControlSchemaValue>(_ name: String, description: String, input: Input.Type, value: Value.Type, errors: JSON? = nil, load: @escaping @MainActor (Input) async throws -> Value) {
        let errorSchema = errors ?? defaultErrorSchema
        register(name, kind: "query", description: description, input: Input.controlSchema, output: Self.envelope(AsyncValue<Value>.schema(errors: errorSchema), command: false), noInput: Input.self == EmptyInput.self)
        parameterizedQueries[name] = AsyncQuery(name: name, error: errorSchema, load: load)
    }
    public func registerProjectedQuery<Input: ControlSchemaValue, Value: ControlSchemaValue>(_ name: String, description: String, input: Input.Type, value: Value.Type, errors: JSON? = nil, read: @escaping @MainActor (Input) -> Value) {
        register(name, kind: "query", description: description, input: Input.controlSchema, output: Self.envelope(Value.schema(errors: errors ?? defaultErrorSchema), command: false), noInput: Input.self == EmptyInput.self)
        parameterizedQueries[name] = ProjectedQuery(read: read)
    }
    public func registerCommand<Input: ControlSchemaValue, Output: ControlSchemaValue>(_ name: String, description: String, input: Input.Type, output: Output.Type, errors: JSON? = nil, run: @escaping @MainActor (Input) throws -> Output) {
        register(name, kind: "command", description: description, input: Input.controlSchema, output: Self.envelope(Output.controlSchema, command: true), noInput: Input.self == EmptyInput.self)
        commands[name] = Command(error: errors ?? defaultErrorSchema, run: run)
    }
    private func register(_ name: String, kind: String, description: String, input: JSON, output: JSON, noInput: Bool) {
        precondition(!operations.contains { $0.name == name }, "Duplicate control operation \(name)")
        precondition(!description.isEmpty, "Descriptions must not be empty")
        do { try Schema.validate(Schema.example(input), against: input) }
        catch { preconditionFailure("Cannot generate a valid example for \(name): \(error)") }
        operations.append(Operation(name: name, kind: kind, description: description, input: input, output: output, noInput: noInput))
    }
    private static func envelope(_ value: JSON, command: Bool) -> JSON {
        let name = command ? "result" : "value"
        var fields: [String: JSON] = [name: value, "revision": .object(["type": .string("integer"), "minimum": .number(0)])]
        if command { fields["queries"] = .object(["type": .string("array"), "items": .object([:])]) }
        return .object(["type": .string("object"), "properties": .object(fields),
                        "required": .array([.string(name), .string("revision")]), "additionalProperties": .bool(false)])
    }

    public func read<Value: ControlSchemaValue>(_ name: String, as type: Value.Type) -> Snapshot<Value> {
        guard let query = queries[name] as? Query<Value> else { preconditionFailure("Generated query type mismatch: \(name)") }
        return Snapshot(value: query.value, revision: revision)
    }
    public func readAsync<Input: ControlSchemaValue, Value: ControlSchemaValue>(_ name: String, input: Input, value: Value.Type) -> Snapshot<AsyncValue<Value>> {
        guard let query = parameterizedQueries[name] as? AsyncQuery<Input, Value> else { preconditionFailure("Generated async query type mismatch: \(name)") }
        let result = query.read(input, runtime: self)
        return Snapshot(value: result, revision: revision)
    }
    public func readProjected<Input: ControlSchemaValue, Value: ControlSchemaValue>(_ name: String, input: Input, value: Value.Type) -> Snapshot<Value> {
        guard let query = parameterizedQueries[name] as? ProjectedQuery<Input, Value> else { preconditionFailure("Generated projected query type mismatch: \(name)") }
        return Snapshot(value: query.read(input), revision: revision)
    }
    public func refetch<Input: ControlSchemaValue, Value: ControlSchemaValue>(_ name: String, input: Input, value: Value.Type) -> TaskRef {
        guard let query = parameterizedQueries[name] as? AsyncQuery<Input, Value> else { preconditionFailure("Generated async query type mismatch: \(name)") }
        return query.refetch(input, runtime: self)
    }
    fileprivate func recordInput(_ input: JSON, for task: TaskRef) {
        taskRecords[recordIndices[task.id]!].input = input
    }
    public func invoke<Input: ControlSchemaValue, Output: ControlSchemaValue>(_ name: String, input: Input, output: Output.Type) throws -> Receipt<Output> {
        guard let command = commands[name] as? Command<Input, Output> else {
            preconditionFailure("Generated command type mismatch: \(name)")
        }
        do {
            let result = try transaction(name: name, input: { try JSON.encode(input) }) { try command.run(input) }
            return Receipt(result: result, revision: revision)
        } catch {
            let failure = ControlError.wrap(error, schema: command.errorSchema)
            present(failure)
            throw failure
        }
    }
    private func transaction<Result>(name: String, input: @escaping () throws -> JSON, _ body: () throws -> Result) throws -> Result {
        precondition(!inCommand, "Commands must not dispatch another command inside an open transaction")
        inCommand = true
        currentCommand = name
        currentInput = input
        currentInputData = nil
        currentInputValue = nil
        defer { inCommand = false; currentCommand = nil; currentInput = nil; currentInputData = nil; currentInputValue = nil }
        let result = try body()
        commit()
        return result
    }
    private func execute(_ name: String, input: JSON) throws -> JSON {
        let op = try operation(name, kind: "command")
        try Schema.validate(input, against: op.input)
        guard let command = commands[name] else { throw ControlError("UnknownOp", name) }
        do { return try transaction(name: name, input: { input }) { try command.invokeJSON(input) } }
        catch { throw ControlError.wrap(error, schema: command.errorSchema) }
    }
    private func commit() {
        for query in queries.values { query.refresh() }
        revision += 1
        for (id, (name, input)) in subscriptions {
            guard let value = try? queryValue(name, input: input) else { continue }
            transport?.notify(.object(["subscriptionId": .string(id), "query": .string(name), "value": value, "revision": .number(Double(revision))]))
        }
        for observer in snapshotObservers.values { observer() }
    }

    /// One lifetime-owned supervisor parents all tracked work in a task group.
    /// Closing the control scope cancels children and waits for them to unwind.
    private func intentValue() -> JSON {
        if let currentInputValue { return currentInputValue }
        guard let currentInput else { preconditionFailure("Keyed tasks must start inside a command") }
        do {
            let value = try currentInput()
            currentInputValue = value
            return value
        } catch { preconditionFailure("Control command input must encode its declared schema: \(error)") }
    }
    private func intentData() -> Data {
        if let currentInputData { return currentInputData }
        do {
            let value = try intentValue().canonicalData()
            currentInputData = value
            return value
        } catch { preconditionFailure("Control command input must encode its declared schema: \(error)") }
    }
    public func pendingTask(_ command: String, key: String) -> TaskRef? {
        guard let flight = flights[command]?[key],
              recordIndices[flight.reference.id].map({ taskRecords[$0].status == "pending" }) == true,
              flight.input == intentData() else { return nil }
        return flight.reference
    }

    public func task(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil,
                     errors: JSON? = nil, onSuccess: @escaping @MainActor () -> Void = {},
                     onFailure: @escaping @MainActor (ControlError) -> Void = { _ in },
                     work: @escaping @MainActor (ControlTaskContext) async throws -> Void,
                     rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
        enqueueTask(name, key: key, optimistic: optimistic, errors: errors, onSuccess: onSuccess, onFailure: onFailure,
                    work: { context in try await work(context); return .null }, rollback: rollback)
    }

    /// Return a serializable outcome; it is published only when the task succeeds.
    public func task<Result: Encodable & Sendable>(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil,
                     errors: JSON? = nil, onSuccess: @escaping @MainActor () -> Void = {},
                     onFailure: @escaping @MainActor (ControlError) -> Void = { _ in },
                     work: @escaping @MainActor (ControlTaskContext) async throws -> Result,
                     rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
        enqueueTask(name, key: key, optimistic: optimistic, errors: errors, onSuccess: onSuccess, onFailure: onFailure,
                    work: { context in try JSON.encode(try await work(context)) }, rollback: rollback)
    }

    private func enqueueTask(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil,
                     errors: JSON? = nil, onSuccess: @escaping @MainActor () -> Void = {},
                     onFailure: @escaping @MainActor (ControlError) -> Void = { _ in },
                     work: @escaping @MainActor (ControlTaskContext) async throws -> JSON,
                     rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
        guard let name = name ?? currentCommand else { preconditionFailure("An unnamed task must start inside a command") }
        if let key, let pending = pendingTask(name, key: key) { return pending }
        let previous = key.flatMap { flights[name]?[$0] }
        let input = key == nil ? nil : intentData()
        let idempotencyKey: String
        if let previous, previous.input == input, recordIndices[previous.reference.id].map({ taskRecords[$0].status == "failed" }) == true {
            idempotencyKey = previous.idempotencyKey
        } else { idempotencyKey = UUID().uuidString }
        let priorJob = previous.flatMap { pendingJobs[$0.reference.id] }
        nextTaskID += 1
        let reference = TaskRef(id: nextTaskID, name: name)
        recordIndices[reference.id] = taskRecords.count
        taskRecords.append(ControlTask(id: reference.id, name: name, key: key, idempotencyKey: idempotencyKey, status: "pending",
                                       input: currentInput == nil ? nil : intentValue()))
        if let key, let input { flights[name, default: [:]][key] = Flight(reference: reference, input: input, idempotencyKey: idempotencyKey) }
        let settlement = key == nil ? nil : AsyncStream<Void>.makeStream()
        let context = ControlTaskContext(idempotencyKey: idempotencyKey, trackRefetch: { [weak self] child in
            self?.trackChild(child.id, parent: reference.id)
        }, commitState: { [weak self] in self?.publishTaskCommit(reference.id) },
           independentState: { [weak self] in self?.commit() })
        let job = Job(id: reference.id, name: name, key: key, context: context,
                      overlayID: optimistic.map { _ in UUID() }, optimistic: optimistic,
                      errorSchema: errors ?? currentCommand.flatMap { commands[$0]?.errorSchema } ?? defaultErrorSchema,
                      work: work, rollback: rollback, onFailure: onFailure, onSuccess: onSuccess, predecessor: priorJob?.settlement,
                      settlement: settlement?.stream, settle: settlement?.continuation)
        pendingJobs[job.id] = job
        if let overlayID = job.overlayID {
            activeOverlays.insert(job.id)
            optimistic?.install(overlayID)
        }
        if supervisor == nil {
            let (stream, continuation) = AsyncStream<Job>.makeStream()
            self.continuation = continuation
            supervisor = Task { [weak self] in
                await withTaskGroup(of: Void.self) { group in
                    for await job in stream {
                        if Task.isCancelled { break }
                        group.addTask { [weak self] in await self?.perform(job) }
                    }
                    group.cancelAll()
                }
            }
        }
        continuation?.yield(job)
        return reference
    }
    private func removeOverlay(_ job: Job) {
        activeOverlays.remove(job.id)
        if let overlayID = job.overlayID { job.optimistic?.remove(overlayID) }
    }
    fileprivate func stageFetchPublication(_ id: Int, publish: @escaping @MainActor () -> Void) {
        fetchPublications[id] = publish
    }
    private func publishTaskCommit(_ id: Int) {
        if let job = pendingJobs[id] { releaseOverlay(job) }
        publishReadyFetches()
        commit()
    }
    fileprivate func replaceFetch(_ previous: TaskRef, with next: TaskRef) {
        if fetchPublications[previous.id] != nil {
            fetchPredecessors[next.id] = previous.id
            return
        }
        fetchPredecessors[next.id] = fetchPredecessors.removeValue(forKey: previous.id)
        completedChildren.remove(previous.id)
        for parent in taskParents.removeValue(forKey: previous.id) ?? [] {
            childTasks[parent]?.remove(previous.id)
            childTasks[parent, default: []].insert(next.id)
            taskParents[next.id, default: []].insert(parent)
        }
        guard let job = pendingJobs.removeValue(forKey: previous.id) else { return }
        fail(job, error: ControlError("Cancelled", "Fetch superseded"))
        job.settle?.finish()
        pruneTaskHistory()
        if !inCommand { commit() }
    }
    private func trackChild(_ child: Int, parent: Int) {
        guard child != parent, pendingJobs[child] != nil, pendingJobs[parent] != nil else { return }
        childTasks[parent, default: []].insert(child)
        taskParents[child, default: []].insert(parent)
    }
    private func releaseChildren(of id: Int, succeeded: Bool) {
        if let parents = taskParents[id] {
            completedChildren.insert(id)
            if !succeeded {
                for parent in parents {
                    failedChildren.insert(parent)
                    if let job = overlayHolds.removeValue(forKey: parent) ?? pendingJobs[parent] { removeOverlay(job) }
                }
            }
        }
        publishReadyFetches()
    }
    private func publicationIsBlocked(_ id: Int, ready: Set<Int>) -> Bool {
        var epoch: Int? = id
        while let current = epoch {
            if taskParents[current]?.contains(where: { activeOverlays.contains($0) && !ready.contains($0) }) == true { return true }
            epoch = fetchPredecessors[current]
        }
        return false
    }
    private func publishReadyFetches() {
        var ready = Set(childTasks.compactMap { parent, children in
            activeOverlays.contains(parent) && pendingJobs[parent] == nil && children.allSatisfy(completedChildren.contains) ? parent : nil
        })
        // A shared fetch cannot publish while any of its owners still needs that overlay.
        while let blocked = ready.first(where: { parent in
            childTasks[parent]?.contains(where: { publicationIsBlocked($0, ready: ready) }) == true
        }) { ready.remove(blocked) }
        for parent in ready {
            if let job = overlayHolds.removeValue(forKey: parent) { releaseOverlay(job) }
        }
        let released = childTasks.keys.filter { !activeOverlays.contains($0) }
        for parent in released {
            overlayHolds[parent] = nil
            if pendingJobs[parent] == nil { failedChildren.remove(parent) }
            for child in childTasks.removeValue(forKey: parent) ?? [] {
                taskParents[child]?.remove(parent)
                if taskParents[child]?.isEmpty == true {
                    taskParents[child] = nil
                    completedChildren.remove(child)
                }
            }
        }
        // Monotonic task IDs preserve each source's publication epoch order.
        for id in fetchPublications.keys.sorted() {
            guard taskParents[id]?.isEmpty != false else { continue }
            if let previous = fetchPredecessors[id], fetchPublications[previous] != nil { continue }
            fetchPredecessors[id] = nil
            fetchPublications.removeValue(forKey: id)?()
        }
    }
    private func releasePredecessors(of job: Job) {
        guard let key = job.key else { return }
        let ids = overlayHolds.compactMap { id, previous in
            id < job.id && previous.name == job.name && previous.key == key ? id : nil
        }
        for id in ids {
            // A same-key acknowledgement must not split an unpublished shared-source cohort.
            let sharedStagedSource = childTasks[id]?.contains(where: { child in
                fetchPublications[child] != nil &&
                taskParents[child]?.contains(where: { $0 != id && activeOverlays.contains($0) }) == true
            }) == true
            if sharedStagedSource { continue }
            if let previous = overlayHolds.removeValue(forKey: id) { removeOverlay(previous) }
        }
    }
    private func releaseOverlay(_ job: Job) {
        removeOverlay(job)
        releasePredecessors(of: job)
    }
    private func perform(_ job: Job) async {
        do {
            if let predecessor = job.predecessor { for await _ in predecessor {} }
            try Task.checkCancellation()
            guard pendingJobs[job.id] != nil else { return }
            let result = try await ControlTaskScope.$publishAuthoritative.withValue({ [weak self] in self?.publishTaskCommit(job.id) }) {
                try await ControlTaskScope.$overlayID.withValue(job.overlayID) { try await job.work(job.context) }
            }
            guard pendingJobs[job.id] != nil else { return }
            job.onSuccess()
            if childTasks[job.id]?.isEmpty == false { overlayHolds[job.id] = job }
            else if failedChildren.remove(job.id) != nil { removeOverlay(job) }
            else { releaseOverlay(job) }
            taskRecords[recordIndices[job.id]!].status = "done"
            taskRecords[recordIndices[job.id]!].result = result
            retainSettled(job.id)
        } catch {
            guard pendingJobs[job.id] != nil else { return }
            fail(job, error: error)
        }
        pendingJobs[job.id] = nil
        releaseChildren(of: job.id, succeeded: taskRecords[recordIndices[job.id]!].status == "done")
        pruneTaskHistory()
        commit()
        job.settle?.finish()
    }
    private func fail(_ job: Job, error: any Error) {
        removeOverlay(job)
        job.rollback()
        let failure = ControlError.wrap(error, schema: job.errorSchema)
        job.onFailure(failure)
        taskRecords[recordIndices[job.id]!].status = "failed"
        taskRecords[recordIndices[job.id]!].error = failure
        retainSettled(job.id)
    }
    private func retainSettled(_ id: Int) {
        recentSettled.append(id)
        if recentSettled.count > 100 { recentSettled.removeFirst() }
        if let index = recordIndices[id], let waiters = outcomeWaiters.removeValue(forKey: id) {
            for waiter in waiters.values { waiter.resume(returning: taskRecords[index]) }
        }
    }
    private func pruneTaskHistory() {
        guard taskRecords.count > 100 else { return }
        var latest: [String: [String?: Int]] = [:]
        var keep = Set(recentSettled)
        for record in taskRecords {
            latest[record.name, default: [:]][record.key] = record.id
        }
        for byKey in latest.values { keep.formUnion(byKey.values) }
        taskRecords.removeAll { $0.status != "pending" && !keep.contains($0.id) }
        recordIndices = Dictionary(uniqueKeysWithValues: taskRecords.enumerated().map { ($0.element.id, $0.offset) })
    }

    /// Sampled synchronously on MainActor together with the pending task set.
    public func setExternalIdle(_ predicate: @escaping @MainActor () -> Bool) { externalIdle = predicate }


    private func operation(_ name: String, kind: String) throws -> Operation {
        guard let operation = operations.first(where: { $0.name == name && $0.kind == kind }) else { throw ControlError("UnknownOp", name) }
        return operation
    }
    private func queryValue(_ name: String, input: JSON) throws -> JSON {
        let op = try operation(name, kind: "query")
        try Schema.validate(input, against: op.input)
        if let query = queries[name] { return try query.json() }
        guard let query = parameterizedQueries[name] else { throw ControlError("UnknownOp", name) }
        return try query.json(input, runtime: self)
    }
    private func snapshot(_ name: String, input: JSON = .object([:])) throws -> JSON {
        let value = try queryValue(name, input: input)
        return .object(["value": value, "revision": .number(Double(revision))])
    }
    private func names(_ value: JSON?) throws -> [(String, JSON)] {
        guard let value else { return [] }
        guard let values = value.elements else { throw ControlError("InvalidInput", "Expected query selections") }
        return try values.map {
            guard let name = $0.text ?? $0["name"].text else { throw ControlError("InvalidInput", "Expected query name") }
            let op = try operation(name, kind: "query")
            let input = $0.text == nil ? ($0.fields?["input"] ?? .object([:])) : .object([:])
            try Schema.validate(input, against: op.input)
            return (name, input)
        }
    }
    private func snapshots(_ selected: [(String, JSON)]) throws -> JSON {
        .array(try selected.map { name, input in
            .object(["name": .string(name), "input": input, "value": try queryValue(name, input: input)])
        })
    }

    /// Capture every committed frame synchronously, without publishing a revision.
    /// The caller owns the observer and must remove it when finished.
    public func observeSnapshots(_ selections: JSON,
                                 observer: @escaping @MainActor (Result<JSON, ControlError>) -> Void) throws -> (id: UUID, initial: JSON) {
        let selected = try names(selections)
        let initial: JSON = .object(["revision": .number(Double(revision)), "queries": try snapshots(selected)])
        let id = UUID()
        snapshotObservers[id] = { [weak self] in
            guard let self else { return }
            do { observer(.success(.object(["revision": .number(Double(self.revision)), "queries": try self.snapshots(selected)]))) }
            catch { observer(.failure(ControlError.wrap(error))) }
        }
        return (id, initial)
    }
    public func removeSnapshotObserver(_ id: UUID) { snapshotObservers[id] = nil }
    private func taskJSON() throws -> JSON { try JSON.encode(taskRecords) }
    private func milliseconds(_ value: JSON?) throws -> Double {
        guard let value else { return 5000 }
        guard let n = value.number, n >= 0, n <= 300000 else { throw ControlError("InvalidInput", "timeoutMs must be 0..300000") }
        return n
    }

    public func description(environment: [String: String] = ProcessInfo.processInfo.environment) -> JSON {
        let display = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "Development"
        var result: [String: JSON] = ["app": .string(app), "build": .object(["displayVersion": .string(display)]),
            "protocolVersion": .number(3), "capabilities": .array(["v3.1", "app.snapshot", "app.idle", "app.tasks", "returnQueries", "app.subscribe", "app.wait", "app.logs"].map(JSON.string)),
            "ops": .array(operations.map(\.json))]
        // FNV-1a is a deterministic cache key, not an authentication primitive.
        let bytes = try! JSON.object(result).canonicalData()
        var hash: UInt64 = 14695981039346656037
        for byte in bytes { hash = (hash ^ UInt64(byte)) &* 1099511628211 }
        let suffix = String(format: "%016llx", hash).prefix(12)
        let buildID = environment["APPCTL_BUILD_ID"] ?? Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "dev"
        result["build"] = .object(["displayVersion": .string(display), "machineVersion": .string("\(buildID)-\(suffix)")])
        return .object(result)
    }

    public func dispatch(_ method: String, params: JSON = .object([:])) async throws -> JSON {
        do {
            let result = try await handle(method, params)
            log(method, params, error: nil)
            return result
        } catch {
            let failure = ControlError.wrap(error)
            log(method, params, error: failure)
            throw failure
        }
    }
    private func log(_ method: String, _ params: JSON, error: ControlError?) {
        logSequence += 1
        var fields: [String: JSON] = ["sequence": .number(Double(logSequence)), "time": .string(ISO8601DateFormatter().string(from: Date())), "method": .string(method)]
        if let name = params["name"].text ?? params["query"].text { fields["name"] = .string(name) }
        if let error { fields["tag"] = .string(error.tag) }
        logs.append(.object(fields))
        if logs.count > 200 { logs.removeFirst(logs.count - 200) }
    }
    private func handle(_ method: String, _ params: JSON) async throws -> JSON {
        guard let p = params.fields else { throw ControlError("InvalidInput", "Expected params object") }
        switch method {
        case "app.describe": return description()
        case "app.query", "app.subscribe":
            guard let name = p["name"]?.text ?? p["query"]?.text else { throw ControlError("InvalidInput", "Missing query name") }
            let input = p["input"] ?? .object([:])
            let frame = try snapshot(name, input: input)
            if method == "app.query" { return frame }
            let id = UUID().uuidString
            subscriptions[id] = (name, input)
            return .object(["subscriptionId": .string(id), "value": frame["value"], "revision": frame["revision"]])
        case "app.unsubscribe":
            guard let id = p["subscriptionId"]?.text else { throw ControlError("InvalidInput", "Missing subscriptionId") }
            subscriptions[id] = nil
            return .object([:])
        case "app.invoke":
            let selected = try names(p["returnQueries"])
            guard let name = p["name"]?.text else { throw ControlError("InvalidInput", "Missing command name") }
            let result = try execute(name, input: p["input"] ?? .object([:]))
            return .object(["result": result, "revision": .number(Double(revision)), "queries": try snapshots(selected)])
        case "app.snapshot":
            guard let value = p["queries"] else { throw ControlError("InvalidInput", "Missing queries") }
            let selected = try names(value)
            return .object(["revision": .number(Double(revision)), "queries": try snapshots(selected)])
        case "app.tasks": return .object(["value": try taskJSON(), "revision": .number(Double(revision))])
        case "app.logs": return .array(logs.filter { ($0["sequence"].number ?? 0) > (p["since"]?.number ?? 0) })
        case "app.idle", "app.wait":
            let selected = try names(p["returnQueries"])
            let deadline = ContinuousClock.now.advanced(by: .milliseconds(try milliseconds(p["timeoutMs"])))
            let name = p["query"]?.text ?? ""
            let input = p["input"] ?? .object([:])
            let predicate = p["predicate"] ?? .null
            if method == "app.wait" { _ = try matches(queryValue(name, input: input), predicate: predicate) }
            // A selected lazy query may start tracked work; warm it before sampling idle.
            if method == "app.idle" { _ = try snapshots(selected) }
            while true {
                if method == "app.wait", try matches(queryValue(name, input: input), predicate: predicate) { return try snapshot(name, input: input) }
                if method == "app.idle", !taskRecords.contains(where: { $0.status == "pending" }), externalIdle() {
                    return .object(["revision": .number(Double(revision)), "tasks": try taskJSON(), "queries": try snapshots(selected)])
                }
                if ContinuousClock.now >= deadline { throw ControlError(method == "app.idle" ? "NotIdle" : "Timeout", "Deadline exceeded") }
                try await Task.sleep(for: .milliseconds(5))
            }
        case "app.screenshot": throw ControlError("CapabilityUnavailable", "Use the rendered Inbox window capture executable")
        default: throw ControlError("MethodNotFound", method)
        }
    }

    private func matches(_ value: JSON, predicate: JSON) throws -> Bool {
        guard let pointer = predicate["pointer"].text, pointer.isEmpty || pointer.hasPrefix("/"), let op = predicate["op"].text,
              ["equals", "gte", "lte", "contains", "exists"].contains(op) else { throw ControlError("InvalidInput", "Invalid predicate") }
        var value = value
        var exists = true
        for part in pointer.split(separator: "/", omittingEmptySubsequences: false).dropFirst() {
            // Reject invalid RFC 6901 escapes instead of accepting ambiguous pointers.
            let raw = String(part)
            let stripped = raw.replacingOccurrences(of: "~0", with: "").replacingOccurrences(of: "~1", with: "")
            guard !stripped.contains("~") else { throw ControlError("InvalidInput", "Invalid pointer escape") }
            let key = raw.replacingOccurrences(of: "~1", with: "/").replacingOccurrences(of: "~0", with: "~")
            if let next = value.fields?[key] { value = next }
            else if let array = value.elements, let i = Int(key), i >= 0, array.indices.contains(i), String(i) == key { value = array[i] }
            else { exists = false; value = .null }
        }
        let target = predicate["value"]
        switch op {
        case "exists":
            guard target == .null || target == .bool(true) || target == .bool(false) else { throw ControlError("InvalidInput", "exists expects boolean") }
            return exists == (target != .bool(false))
        case "equals": return exists && value == target
        case "gte", "lte":
            guard let b = target.number else { throw ControlError("InvalidInput", "Numeric predicate expects a number") }
            guard let a = value.number else { return false }
            return op == "gte" ? a >= b : a <= b
        default:
            if let array = value.elements { return array.contains(target) }
            guard let text = target.text else { throw ControlError("InvalidInput", "Substring predicate expects string") }
            return value.text?.contains(text) ?? false
        }
    }

    /// Schedules are scope-owned, not tracked work: idle waits only for each tick's tasks.
    @discardableResult
    public func poll(every interval: Duration, whileVisible: @escaping @MainActor () -> Bool = { true },
                     command: @escaping @MainActor () throws -> Void) -> UUID {
        precondition(interval > .zero, "Polling interval must be positive")
        let id = UUID()
        polls[id] = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(for: interval)
                    try Task.checkCancellation()
                    if whileVisible() { try command() }
                } catch is CancellationError { break }
                catch { self?.present(error) }
            }
        }
        return id
    }
    public func cancelPoll(_ id: UUID) { polls.removeValue(forKey: id)?.cancel() }
    public private(set) var commandError: ControlError?
    public func present(_ error: any Error) { commandError = ControlError.wrap(error) }
    public func dismissError() { commandError = nil }

    public func serve() async throws {
        do { try await run() }
        catch { await stop(); throw error }
        await stop()
    }

    public func run() async throws {
        #if DEBUG
        let owner = try OwnerConfiguration(app: app)
        guard let owner else { try await waitForCancellation(); return }
        let transport = ControlTransport(runtime: self, owner: owner)
        self.transport = transport
        defer { self.transport = nil }
        try await transport.run()
        #else
        try await waitForCancellation()
        #endif
    }
    private func waitForCancellation() async throws { while !Task.isCancelled { try await Task.sleep(for: .seconds(3600)) } }
    public func stop() async {
        transport?.stop()
        let schedules = Array(polls.values)
        polls.removeAll()
        snapshotObservers.removeAll()
        for schedule in schedules { schedule.cancel() }
        for schedule in schedules { await schedule.value }
        subscriptions.removeAll()
        let cancelled = !pendingJobs.isEmpty || !overlayHolds.isEmpty
        // Publish cancellation synchronously in reverse issue order before children unwind.
        for job in pendingJobs.values.sorted(by: { $0.id > $1.id }) {
            fail(job, error: ControlError("Cancelled", "Control scope closed"))
            job.settle?.finish()
        }
        pendingJobs.removeAll()
        for job in overlayHolds.values { removeOverlay(job) }
        overlayHolds.removeAll()
        publishReadyFetches()
        activeOverlays.removeAll()
        completedChildren.removeAll()
        fetchPublications.removeAll()
        fetchPredecessors.removeAll()
        childTasks.removeAll()
        taskParents.removeAll()
        failedChildren.removeAll()
        continuation?.finish()
        supervisor?.cancel()
        await supervisor?.value
        supervisor = nil
        continuation = nil
        pruneTaskHistory()
        if cancelled { commit() }
    }
}
