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
    struct Entry { var value: AsyncValue<Value>; var pending: TaskRef? }
    let name: String
    let load: @MainActor (Input) async throws -> Value
    let errorSchema: JSON?
    var entries: [Data: Entry] = [:]
    init(name: String, error: JSON?, load: @escaping @MainActor (Input) async throws -> Value) { self.name = name; errorSchema = error; self.load = load }

    func key(_ input: Input) -> Data {
        do { return try JSON.encode(input).canonicalData() }
        catch { preconditionFailure("ControlSchemaValue must encode its declared input: \(error)") }
    }
    func read(_ input: Input, runtime: AppControl) -> AsyncValue<Value> {
        let key = key(input)
        if let entry = entries[key] { return entry.value }
        _ = refetch(input, runtime: runtime)
        return entries[key]!.value
    }
    func refetch(_ input: Input, runtime: AppControl) -> TaskRef {
        let key = key(input)
        if let pending = entries[key]?.pending { return pending }
        let previous = entries[key]?.value.previous
        let previousError: ControlError?
        if case .failure(let error, _) = entries[key]?.value { previousError = error }
        else { previousError = nil }
        let task = runtime.task("\(name).fetch") { [self] _ in
            do {
                let value = try await load(input)
                entries[key] = Entry(value: .success(value), pending: nil)
            } catch {
                let failure = ControlError.wrap(error, schema: errorSchema)
                entries[key] = Entry(value: .failure(failure, previous: previous), pending: nil)
                throw failure
            }
        }
        entries[key] = Entry(value: .loading(previous: previous, error: previousError), pending: task)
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
    @ObservationIgnored private var currentInput: (() throws -> Data)?
    @ObservationIgnored private var currentInputData: Data?
    @ObservationIgnored private var taskRecords: [ControlTask] = []
    @ObservationIgnored private var flights: [String: [String: Flight]] = [:]
    @ObservationIgnored private var polls: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var pendingJobs: [Int: Job] = [:]
    @ObservationIgnored private var externalIdle: @MainActor () -> Bool = { true }
    @ObservationIgnored private var supervisor: Task<Void, Never>?
    @ObservationIgnored private var continuation: AsyncStream<Job>.Continuation?
    @ObservationIgnored private var subscriptions: [String: (String, JSON)] = [:]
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
        let context: ControlTaskContext
        let overlayID: UUID?
        let optimistic: OptimisticPatch?
        let errorSchema: JSON?
        let work: @MainActor @Sendable (ControlTaskContext) async throws -> Void
        let rollback: @MainActor @Sendable () -> Void
        let predecessor: AsyncStream<Void>?
        let settlement: AsyncStream<Void>?
        let settle: AsyncStream<Void>.Continuation?
        @MainActor func removeOverlay() { if let overlayID { optimistic?.remove(overlayID) } }
    }
    public var tasks: Snapshot<[ControlTask]> { Snapshot(value: taskRecords, revision: revision) }
    public func latestTask(command: String, key: String? = nil) -> ControlTask? {
        taskRecords.last { $0.name == command && $0.key == key }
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
    public func invoke<Input: ControlSchemaValue, Output: ControlSchemaValue>(_ name: String, input: Input, output: Output.Type) throws -> Receipt<Output> {
        guard let command = commands[name] as? Command<Input, Output> else {
            preconditionFailure("Generated command type mismatch: \(name)")
        }
        do {
            let result = try transaction(name: name, input: { try JSON.encode(input).canonicalData() }) { try command.run(input) }
            return Receipt(result: result, revision: revision)
        } catch {
            let failure = ControlError.wrap(error, schema: command.errorSchema)
            present(failure)
            throw failure
        }
    }
    private func transaction<Result>(name: String, input: @escaping () throws -> Data, _ body: () throws -> Result) throws -> Result {
        precondition(!inCommand, "Commands must not dispatch another command inside an open transaction")
        inCommand = true
        currentCommand = name
        currentInput = input
        currentInputData = nil
        defer { inCommand = false; currentCommand = nil; currentInput = nil; currentInputData = nil }
        let result = try body()
        commit()
        return result
    }
    private func execute(_ name: String, input: JSON) throws -> JSON {
        let op = try operation(name, kind: "command")
        try Schema.validate(input, against: op.input)
        guard let command = commands[name] else { throw ControlError("UnknownOp", name) }
        do { return try transaction(name: name, input: { try input.canonicalData() }) { try command.invokeJSON(input) } }
        catch { throw ControlError.wrap(error, schema: command.errorSchema) }
    }
    private func commit() {
        for query in queries.values { query.refresh() }
        revision += 1
        for (id, (name, input)) in subscriptions {
            guard let value = try? queryValue(name, input: input) else { continue }
            transport?.notify(.object(["subscriptionId": .string(id), "query": .string(name), "value": value, "revision": .number(Double(revision))]))
        }
    }

    /// One lifetime-owned supervisor parents all tracked work in a task group.
    /// Closing the control scope cancels children and waits for them to unwind.
    private func intentData() -> Data {
        if let currentInputData { return currentInputData }
        guard let currentInput else { preconditionFailure("Keyed tasks must start inside a command") }
        do {
            let value = try currentInput()
            currentInputData = value
            return value
        } catch { preconditionFailure("Control command input must encode its declared schema: \(error)") }
    }
    public func pendingTask(_ command: String, key: String) -> TaskRef? {
        guard let flight = flights[command]?[key],
              taskRecords[flight.reference.id - 1].status == "pending",
              flight.input == intentData() else { return nil }
        return flight.reference
    }

    public func task(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil,
                     work: @escaping @MainActor (ControlTaskContext) async throws -> Void,
                     rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
        guard let name = name ?? currentCommand else { preconditionFailure("An unnamed task must start inside a command") }
        if let key, let pending = pendingTask(name, key: key) { return pending }
        let previous = key.flatMap { flights[name]?[$0] }
        let input = key == nil ? nil : intentData()
        let idempotencyKey: String
        if let previous, previous.input == input, taskRecords[previous.reference.id - 1].status == "failed" {
            idempotencyKey = previous.idempotencyKey
        } else { idempotencyKey = UUID().uuidString }
        let priorJob = previous.flatMap { pendingJobs[$0.reference.id] }
        priorJob?.removeOverlay()
        let reference = TaskRef(id: taskRecords.count + 1, name: name)
        taskRecords.append(ControlTask(id: reference.id, name: name, key: key, idempotencyKey: idempotencyKey, status: "pending"))
        if let key, let input { flights[name, default: [:]][key] = Flight(reference: reference, input: input, idempotencyKey: idempotencyKey) }
        let settlement = key == nil ? nil : AsyncStream<Void>.makeStream()
        let job = Job(id: reference.id, context: ControlTaskContext(idempotencyKey: idempotencyKey),
                      overlayID: optimistic.map { _ in UUID() }, optimistic: optimistic,
                      errorSchema: currentCommand.flatMap { commands[$0]?.errorSchema } ?? defaultErrorSchema,
                      work: work, rollback: rollback, predecessor: priorJob?.settlement,
                      settlement: settlement?.stream, settle: settlement?.continuation)
        pendingJobs[job.id] = job
        if let overlayID = job.overlayID { optimistic?.install(overlayID) }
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
    private func perform(_ job: Job) async {
        do {
            if let predecessor = job.predecessor { for await _ in predecessor {} }
            try Task.checkCancellation()
            try await job.work(job.context)
            job.removeOverlay()
            taskRecords[job.id - 1].status = "done"
        } catch {
            fail(job, error: error)
        }
        pendingJobs[job.id] = nil
        let record = taskRecords[job.id - 1]
        if record.status == "done", let key = record.key, flights[record.name]?[key]?.reference.id == job.id {
            flights[record.name]?[key] = nil
        }
        commit()
        job.settle?.finish()
    }
    private func fail(_ job: Job, error: any Error) {
        job.removeOverlay()
        job.rollback()
        taskRecords[job.id - 1].status = "failed"
        taskRecords[job.id - 1].error = ControlError.wrap(error, schema: job.errorSchema)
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
        for schedule in schedules { schedule.cancel() }
        for schedule in schedules { await schedule.value }
        subscriptions.removeAll()
        continuation?.finish()
        supervisor?.cancel()
        await supervisor?.value
        supervisor = nil
        continuation = nil
        let cancelled = !pendingJobs.isEmpty
        for job in pendingJobs.values {
            fail(job, error: ControlError("Cancelled", "Control scope closed"))
            job.settle?.finish()
        }
        pendingJobs.removeAll()
        if cancelled { commit() }
    }
}
