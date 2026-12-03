// Input SHA256: 3ce62f995c36a1e7649e89a18a5c4cdaf908fb7c3d951cc760f5da5edc69b6a1
// GENERATED; DO NOT EDIT. effect-swift-ir/1; Effect 4.1.0
import Foundation
import EffectContract

private let document = try! JSONDecoder().decode(JSONValue.self, from: Data("{\"format\":\"effect-swift-ir/1\",\"name\":\"Example\",\"version\":2,\"definitions\":{},\"operations\":[{\"name\":\"Example.Run\",\"request\":{\"kind\":\"object\",\"fields\":{\"commandId\":{\"wire\":{\"kind\":\"string\",\"minLength\":1},\"optional\":false},\"sequence\":{\"wire\":{\"kind\":\"number\",\"integer\":true,\"maximum\":9007199254740991,\"exclusiveMinimum\":0},\"optional\":false},\"payload\":{\"wire\":{\"kind\":\"object\",\"fields\":{},\"additional\":true},\"optional\":false}},\"additional\":true},\"success\":{\"kind\":\"object\",\"fields\":{\"state\":{\"wire\":{\"kind\":\"union\",\"members\":[{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"queued\"},\"optional\":false},\"jobId\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"running\"},\"optional\":false},\"jobId\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"blocked\"},\"optional\":false},\"blockedBy\":{\"wire\":{\"kind\":\"string\"},\"optional\":false},\"reason\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"failed\"},\"optional\":false},\"errorClass\":{\"wire\":{\"kind\":\"string\"},\"optional\":false},\"retryable\":{\"wire\":{\"kind\":\"boolean\"},\"optional\":false},\"failedAt\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"done\"},\"optional\":false},\"revision\":{\"wire\":{\"kind\":\"number\",\"integer\":true,\"minimum\":-9007199254740991,\"maximum\":9007199254740991},\"optional\":false}},\"additional\":true}]},\"optional\":false}},\"additional\":true},\"error\":{\"kind\":\"union\",\"members\":[{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"Unavailable\"},\"optional\":false},\"correlationId\":{\"wire\":{\"kind\":\"string\",\"minLength\":1},\"optional\":false},\"retryable\":{\"wire\":{\"kind\":\"literal\",\"value\":true},\"optional\":false},\"retryAfter\":{\"wire\":{\"kind\":\"number\",\"integer\":false,\"minimum\":0},\"optional\":true}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"Forbidden\"},\"optional\":false},\"correlationId\":{\"wire\":{\"kind\":\"string\",\"minLength\":1},\"optional\":false},\"retryable\":{\"wire\":{\"kind\":\"literal\",\"value\":false},\"optional\":false},\"reason\":{\"wire\":{\"kind\":\"union\",\"members\":[{\"kind\":\"literal\",\"value\":\"device\"},{\"kind\":\"literal\",\"value\":\"operation\"},{\"kind\":\"literal\",\"value\":\"edge\"}]},\"optional\":false}},\"additional\":true}]}}],\"states\":{\"Job\":{\"kind\":\"union\",\"members\":[{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"queued\"},\"optional\":false},\"jobId\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"running\"},\"optional\":false},\"jobId\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"blocked\"},\"optional\":false},\"blockedBy\":{\"wire\":{\"kind\":\"string\"},\"optional\":false},\"reason\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"failed\"},\"optional\":false},\"errorClass\":{\"wire\":{\"kind\":\"string\"},\"optional\":false},\"retryable\":{\"wire\":{\"kind\":\"boolean\"},\"optional\":false},\"failedAt\":{\"wire\":{\"kind\":\"string\"},\"optional\":false}},\"additional\":true},{\"kind\":\"object\",\"fields\":{\"_tag\":{\"wire\":{\"kind\":\"literal\",\"value\":\"done\"},\"optional\":false},\"revision\":{\"wire\":{\"kind\":\"number\",\"integer\":true,\"minimum\":-9007199254740991,\"maximum\":9007199254740991},\"optional\":false}},\"additional\":true}]}}}".utf8))
private let validator = WireValidator(definitions: document.object!["definitions"]!.object!)
private let operations: [JSONValue] = { if case .array(let values) = document.object!["operations"]! { return values }; return [] }()
private func validateEnvelope(_ value: JSONValue, operation: Int) throws {
    guard let envelope = value.object, envelope["version"] == .number(2), let correlation = envelope["correlationId"]?.string, !correlation.isEmpty, let result = envelope["result"]?.object, let tag = result["_tag"]?.string else { throw ContractError.invalid("envelope") }
    switch tag {
    case "Success": guard let success = result["value"] else { throw ContractError.invalid("success") }; try validator.validate(success, schema: operations[operation].object!["success"]!)
    case "Failure": guard let failure = result["error"], failure.object?["correlationId"]?.string == correlation else { throw ContractError.invalid("failure correlation") }; try validator.validate(failure, schema: operations[operation].object!["error"]!)
    default: throw ContractError.invalid("result tag")
    }
}

public indirect enum WState_Job: Codable, Sendable {
    case case0(WState_Job_Case0)
    case case1(WState_Job_Case1)
    case case2(WState_Job_Case2)
    case case3(WState_Job_Case3)
    case case4(WState_Job_Case4)
    case unknown(JSONValue)
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag = try c.decode(String.self, forKey: WireKey("_tag"))
        switch tag {
        case let value where value.utf16.elementsEqual("queued".utf16): self = .case0(try WState_Job_Case0(from: decoder))
        case let value where value.utf16.elementsEqual("running".utf16): self = .case1(try WState_Job_Case1(from: decoder))
        case let value where value.utf16.elementsEqual("blocked".utf16): self = .case2(try WState_Job_Case2(from: decoder))
        case let value where value.utf16.elementsEqual("failed".utf16): self = .case3(try WState_Job_Case3(from: decoder))
        case let value where value.utf16.elementsEqual("done".utf16): self = .case4(try WState_Job_Case4(from: decoder))
        default: self = .unknown(try JSONValue(from: decoder))
        }
    }
    public func encode(to encoder: Encoder) throws {
        switch self {
        case .case0(let value): try value.encode(to: encoder)
        case .case1(let value): try value.encode(to: encoder)
        case .case2(let value): try value.encode(to: encoder)
        case .case3(let value): try value.encode(to: encoder)
        case .case4(let value): try value.encode(to: encoder)
        case .unknown(let value): try value.encode(to: encoder)
        }
    }
}

public struct WState_Job_Case0: Codable, Sendable {
    public let `_tag`: WState_Job_Case0__tag
    public let `jobId`: String
    public init(`_tag`: WState_Job_Case0__tag, `jobId`: String) {
        self.`_tag` = `_tag`
        self.`jobId` = `jobId`
    }
}

public struct WState_Job_Case0__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("queued".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("queued") }
}

public struct WState_Job_Case1: Codable, Sendable {
    public let `_tag`: WState_Job_Case1__tag
    public let `jobId`: String
    public init(`_tag`: WState_Job_Case1__tag, `jobId`: String) {
        self.`_tag` = `_tag`
        self.`jobId` = `jobId`
    }
}

public struct WState_Job_Case1__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("running".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("running") }
}

public struct WState_Job_Case2: Codable, Sendable {
    public let `_tag`: WState_Job_Case2__tag
    public let `blockedBy`: String
    public let `reason`: String
    public init(`_tag`: WState_Job_Case2__tag, `blockedBy`: String, `reason`: String) {
        self.`_tag` = `_tag`
        self.`blockedBy` = `blockedBy`
        self.`reason` = `reason`
    }
}

public struct WState_Job_Case2__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("blocked".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("blocked") }
}

public struct WState_Job_Case3: Codable, Sendable {
    public let `_tag`: WState_Job_Case3__tag
    public let `errorClass`: String
    public let `retryable`: Bool
    public let `failedAt`: String
    public init(`_tag`: WState_Job_Case3__tag, `errorClass`: String, `retryable`: Bool, `failedAt`: String) {
        self.`_tag` = `_tag`
        self.`errorClass` = `errorClass`
        self.`retryable` = `retryable`
        self.`failedAt` = `failedAt`
    }
}

public struct WState_Job_Case3__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("failed".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("failed") }
}

public struct WState_Job_Case4: Codable, Sendable {
    public let `_tag`: WState_Job_Case4__tag
    public let `revision`: Int64
    public init(`_tag`: WState_Job_Case4__tag, `revision`: Int64) {
        self.`_tag` = `_tag`
        self.`revision` = `revision`
    }
}

public struct WState_Job_Case4__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("done".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("done") }
}

public struct WExample_Run_Request: Codable, Sendable {
    public let `commandId`: String
    public let `sequence`: Int64
    public let `payload`: [String: JSONValue]
    public init(`commandId`: String, `sequence`: Int64, `payload`: [String: JSONValue]) {
        self.`commandId` = `commandId`
        self.`sequence` = `sequence`
        self.`payload` = `payload`
    }
}

public struct WExample_Run_Success: Codable, Sendable {
    public let `state`: WExample_Run_Success_state
    public init(`state`: WExample_Run_Success_state) {
        self.`state` = `state`
    }
}

public indirect enum WExample_Run_Success_state: Codable, Sendable {
    case case0(WExample_Run_Success_state_Case0)
    case case1(WExample_Run_Success_state_Case1)
    case case2(WExample_Run_Success_state_Case2)
    case case3(WExample_Run_Success_state_Case3)
    case case4(WExample_Run_Success_state_Case4)
    case unknown(JSONValue)
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag = try c.decode(String.self, forKey: WireKey("_tag"))
        switch tag {
        case let value where value.utf16.elementsEqual("queued".utf16): self = .case0(try WExample_Run_Success_state_Case0(from: decoder))
        case let value where value.utf16.elementsEqual("running".utf16): self = .case1(try WExample_Run_Success_state_Case1(from: decoder))
        case let value where value.utf16.elementsEqual("blocked".utf16): self = .case2(try WExample_Run_Success_state_Case2(from: decoder))
        case let value where value.utf16.elementsEqual("failed".utf16): self = .case3(try WExample_Run_Success_state_Case3(from: decoder))
        case let value where value.utf16.elementsEqual("done".utf16): self = .case4(try WExample_Run_Success_state_Case4(from: decoder))
        default: self = .unknown(try JSONValue(from: decoder))
        }
    }
    public func encode(to encoder: Encoder) throws {
        switch self {
        case .case0(let value): try value.encode(to: encoder)
        case .case1(let value): try value.encode(to: encoder)
        case .case2(let value): try value.encode(to: encoder)
        case .case3(let value): try value.encode(to: encoder)
        case .case4(let value): try value.encode(to: encoder)
        case .unknown(let value): try value.encode(to: encoder)
        }
    }
}

public struct WExample_Run_Success_state_Case0: Codable, Sendable {
    public let `_tag`: WExample_Run_Success_state_Case0__tag
    public let `jobId`: String
    public init(`_tag`: WExample_Run_Success_state_Case0__tag, `jobId`: String) {
        self.`_tag` = `_tag`
        self.`jobId` = `jobId`
    }
}

public struct WExample_Run_Success_state_Case0__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("queued".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("queued") }
}

public struct WExample_Run_Success_state_Case1: Codable, Sendable {
    public let `_tag`: WExample_Run_Success_state_Case1__tag
    public let `jobId`: String
    public init(`_tag`: WExample_Run_Success_state_Case1__tag, `jobId`: String) {
        self.`_tag` = `_tag`
        self.`jobId` = `jobId`
    }
}

public struct WExample_Run_Success_state_Case1__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("running".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("running") }
}

public struct WExample_Run_Success_state_Case2: Codable, Sendable {
    public let `_tag`: WExample_Run_Success_state_Case2__tag
    public let `blockedBy`: String
    public let `reason`: String
    public init(`_tag`: WExample_Run_Success_state_Case2__tag, `blockedBy`: String, `reason`: String) {
        self.`_tag` = `_tag`
        self.`blockedBy` = `blockedBy`
        self.`reason` = `reason`
    }
}

public struct WExample_Run_Success_state_Case2__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("blocked".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("blocked") }
}

public struct WExample_Run_Success_state_Case3: Codable, Sendable {
    public let `_tag`: WExample_Run_Success_state_Case3__tag
    public let `errorClass`: String
    public let `retryable`: Bool
    public let `failedAt`: String
    public init(`_tag`: WExample_Run_Success_state_Case3__tag, `errorClass`: String, `retryable`: Bool, `failedAt`: String) {
        self.`_tag` = `_tag`
        self.`errorClass` = `errorClass`
        self.`retryable` = `retryable`
        self.`failedAt` = `failedAt`
    }
}

public struct WExample_Run_Success_state_Case3__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("failed".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("failed") }
}

public struct WExample_Run_Success_state_Case4: Codable, Sendable {
    public let `_tag`: WExample_Run_Success_state_Case4__tag
    public let `revision`: Int64
    public init(`_tag`: WExample_Run_Success_state_Case4__tag, `revision`: Int64) {
        self.`_tag` = `_tag`
        self.`revision` = `revision`
    }
}

public struct WExample_Run_Success_state_Case4__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("done".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("done") }
}

public indirect enum WExample_Run_Failure: Codable, Sendable {
    case case0(WExample_Run_Failure_Case0)
    case case1(WExample_Run_Failure_Case1)
    case unknown(JSONValue)
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag = try c.decode(String.self, forKey: WireKey("_tag"))
        switch tag {
        case let value where value.utf16.elementsEqual("Unavailable".utf16): self = .case0(try WExample_Run_Failure_Case0(from: decoder))
        case let value where value.utf16.elementsEqual("Forbidden".utf16): self = .case1(try WExample_Run_Failure_Case1(from: decoder))
        default: self = .unknown(try JSONValue(from: decoder))
        }
    }
    public func encode(to encoder: Encoder) throws {
        switch self {
        case .case0(let value): try value.encode(to: encoder)
        case .case1(let value): try value.encode(to: encoder)
        case .unknown(let value): try value.encode(to: encoder)
        }
    }
}

public struct WExample_Run_Failure_Case0: Codable, Sendable {
    public let `_tag`: WExample_Run_Failure_Case0__tag
    public let `correlationId`: String
    public let `retryable`: WExample_Run_Failure_Case0_retryable
    public let `retryAfter`: Double?
    public init(`_tag`: WExample_Run_Failure_Case0__tag, `correlationId`: String, `retryable`: WExample_Run_Failure_Case0_retryable, `retryAfter`: Double? = nil) {
        self.`_tag` = `_tag`
        self.`correlationId` = `correlationId`
        self.`retryable` = `retryable`
        self.`retryAfter` = `retryAfter`
    }
}

public struct WExample_Run_Failure_Case0__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("Unavailable".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("Unavailable") }
}

public struct WExample_Run_Failure_Case0_retryable: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(Bool.self)
        guard value == true else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(true) }
}

public struct WExample_Run_Failure_Case1: Codable, Sendable {
    public let `_tag`: WExample_Run_Failure_Case1__tag
    public let `correlationId`: String
    public let `retryable`: WExample_Run_Failure_Case1_retryable
    public let `reason`: WExample_Run_Failure_Case1_reason
    public init(`_tag`: WExample_Run_Failure_Case1__tag, `correlationId`: String, `retryable`: WExample_Run_Failure_Case1_retryable, `reason`: WExample_Run_Failure_Case1_reason) {
        self.`_tag` = `_tag`
        self.`correlationId` = `correlationId`
        self.`retryable` = `retryable`
        self.`reason` = `reason`
    }
}

public struct WExample_Run_Failure_Case1__tag: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("Forbidden".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("Forbidden") }
}

public struct WExample_Run_Failure_Case1_retryable: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(Bool.self)
        guard value == false else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(false) }
}

public indirect enum WExample_Run_Failure_Case1_reason: Codable, Sendable {
    case case0(WExample_Run_Failure_Case1_reason_Case0)
    case case1(WExample_Run_Failure_Case1_reason_Case1)
    case case2(WExample_Run_Failure_Case1_reason_Case2)
    public init(from decoder: Decoder) throws {
        if let value = try? WExample_Run_Failure_Case1_reason_Case0(from: decoder) { self = .case0(value); return }
        if let value = try? WExample_Run_Failure_Case1_reason_Case1(from: decoder) { self = .case1(value); return }
        if let value = try? WExample_Run_Failure_Case1_reason_Case2(from: decoder) { self = .case2(value); return }
        throw ContractError.invalid("union")
    }
    public func encode(to encoder: Encoder) throws {
        switch self {
        case .case0(let value): try value.encode(to: encoder)
        case .case1(let value): try value.encode(to: encoder)
        case .case2(let value): try value.encode(to: encoder)
        }
    }
}

public struct WExample_Run_Failure_Case1_reason_Case0: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("device".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("device") }
}

public struct WExample_Run_Failure_Case1_reason_Case1: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("operation".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("operation") }
}

public struct WExample_Run_Failure_Case1_reason_Case2: Codable, Sendable {
    public init() {}
    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        guard value.utf16.elementsEqual("edge".utf16) else { throw ContractError.invalid("literal") }
    }
    public func encode(to encoder: Encoder) throws { var c = encoder.singleValueContainer(); try c.encode("edge") }
}

public enum WExample_Run {
    public static let name = "Example.Run"
    public typealias Request = WExample_Run_Request
    public typealias Success = WExample_Run_Success
    public typealias Failure = WExample_Run_Failure
    public static func encode(_ request: Request) throws -> Data {
        let bytes = try JSONEncoder().encode(request)
        let value = try JSONDecoder().decode(JSONValue.self, from: bytes)
        try validator.validate(value, schema: operations[0].object!["request"]!, allowUnknown: false)
        return bytes
    }
    public static func decode(_ data: Data) throws -> Envelope<Success, Failure> {
        let value = try JSONDecoder().decode(JSONValue.self, from: data)
        try validateEnvelope(value, operation: 0)
        return try decodeValue(Envelope<Success, Failure>.self, from: value)
    }
}
