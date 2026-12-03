import Foundation

public enum ControlPlatform {
    public static var current: String {
        #if os(iOS)
        return "ios"
        #elseif os(macOS)
        return "macos"
        #else
        return "unknown"
        #endif
    }
}

struct OwnerConfiguration: Sendable {
    let url: URL
    let token: String
    let instance: String
    let uiAttach: JSON?

    init?(app: String, environment: [String: String] = ProcessInfo.processInfo.environment) throws {
        let explicit = environment["APPCTL_STATE"]
        let path = explicit ?? (environment["XDG_RUNTIME_DIR"] ?? "/tmp") + "/appctl/broker.json"
        if explicit == nil && !FileManager.default.fileExists(atPath: path) { return nil }
        let state = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: URL(fileURLWithPath: path)))
        guard let port = state["port"].number, port.rounded() == port, port > 0, port <= 65535,
              let token = state["token"].text, !token.isEmpty,
              let url = URL(string: "ws://127.0.0.1:\(Int(port))/apps") else {
            throw ControlError("InvalidInput", "Invalid broker discovery document")
        }
        self.url = url
        self.token = token
        self.instance = environment["APPCTL_INSTANCE"] ?? "\(app)-\(ProcessInfo.processInfo.processIdentifier)"
        if let attach = environment["APPCTL_UI_ATTACH"] {
            let value = try JSONDecoder().decode(JSON.self, from: Data(attach.utf8))
            guard value["endpoint"].text != nil, value["targetId"].text != nil else { throw ControlError("InvalidInput", "Invalid APPCTL_UI_ATTACH") }
            self.uiAttach = value
        } else { self.uiAttach = nil }
    }
}

@MainActor final class ControlTransport {
    private unowned let runtime: AppControl
    private let owner: OwnerConfiguration
    private let socket: URLSessionWebSocketTask
    private var notifications: AsyncStream<JSON>.Continuation?

    init(runtime: AppControl, owner: OwnerConfiguration) {
        self.runtime = runtime
        self.owner = owner
        socket = URLSession.shared.webSocketTask(with: owner.url)
    }
    func run() async throws {
        let socket = self.socket
        try await withTaskCancellationHandler {
            socket.resume()
            defer { socket.cancel(with: .goingAway, reason: nil) }
            var registration: [String: JSON] = ["token": .string(owner.token), "app": .string(runtime.app),
                "instanceId": .string(owner.instance), "build": runtime.description()["build"],
                "platform": .string(ControlPlatform.current), "protocolVersion": .number(3)]
            registration["uiAttach"] = owner.uiAttach
            try await send(.object(["jsonrpc": .string("2.0"), "id": .string("register"), "method": .string("broker.register"), "params": .object(registration)]))
            let registered = try await receive()
            guard registered["result"]["registered"] == .bool(true) else { throw ControlError("Unauthorized", "Broker rejected registration") }
            let (notifications, continuation) = AsyncStream<JSON>.makeStream()
            self.notifications = continuation
            defer { self.notifications = nil; continuation.finish() }
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { [self] in
                    for await value in notifications {
                        try Task.checkCancellation()
                        try await self.send(.object(["jsonrpc": .string("2.0"), "method": .string("app.notification"), "params": value]))
                    }
                }
                defer { group.cancelAll() }
                while !Task.isCancelled {
                    let request: JSON
                    do { request = try await receive() }
                    catch is DecodingError { try await send(Self.errorReply(id: .null, error: ControlError("ParseError", "Invalid JSON"))); continue }
                    guard request["jsonrpc"] == .string("2.0"), let method = request["method"].text,
                          request["id"].text != nil || request["id"].number != nil else {
                        try await send(Self.errorReply(id: request["id"], error: ControlError("InvalidRequest", "Invalid JSON-RPC request")))
                        continue
                    }
                    if method == "app.wait" || method == "app.idle" {
                        group.addTask { [self] in try await self.respond(request, method: method) }
                    } else {
                        // Synchronous commands dispatch in receive order. Wait/idle never block this lane.
                        try await respond(request, method: method)
                    }
                }
            }
        } onCancel: { socket.cancel(with: .goingAway, reason: nil) }
    }
    func notify(_ value: JSON) { notifications?.yield(value) }
    func stop() { notifications?.finish(); socket.cancel(with: .goingAway, reason: nil) }

    private func receive() async throws -> JSON {
        let data: Data
        switch try await socket.receive() {
        case .data(let value): data = value
        case .string(let value): data = Data(value.utf8)
        @unknown default: throw ControlError("InvalidRequest", "Unknown WebSocket frame")
        }
        return try JSONDecoder().decode(JSON.self, from: data)
    }
    private func send(_ value: JSON) async throws {
        let data = try value.canonicalData()
        try await socket.send(.string(String(decoding: data, as: UTF8.self)))
    }
    private func respond(_ request: JSON, method: String) async throws {
        let reply: JSON
        do {
            let result = try await runtime.dispatch(method, params: request.fields?["params"] ?? .object([:]))
            reply = .object(["jsonrpc": .string("2.0"), "id": request["id"], "result": result])
        } catch { reply = Self.errorReply(id: request["id"], error: ControlError.wrap(error)) }
        try await send(reply)
    }
    static func errorReply(id: JSON, error: ControlError) -> JSON {
        let code: Int
        switch error.tag {
        case "ParseError": code = -32700
        case "InvalidRequest": code = -32600
        case "MethodNotFound", "UnknownOp": code = -32601
        case "InvalidInput": code = -32602
        case "InternalError": code = -32603
        default: code = -32000
        }
        var data: [String: JSON] = ["tag": .string(error.tag), "message": .string(error.message)]
        if let payload = error.data { data["data"] = payload }
        return .object(["jsonrpc": .string("2.0"), "id": id, "error": .object([
            "code": .number(Double(code)), "message": .string(error.message), "data": .object(data)])])
    }
}
