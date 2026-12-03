import Foundation
import SwiftCompilerPlugin
import SwiftDiagnostics
import SwiftSyntax
import SwiftSyntaxBuilder
import SwiftSyntaxMacros

private struct ControlDiagnostic: DiagnosticMessage {
    let message: String
    let severity: DiagnosticSeverity
    var diagnosticID: MessageID { MessageID(domain: "AppControl", id: message) }
}

private func diagnose(_ message: String, at node: some SyntaxProtocol, in context: some MacroExpansionContext, severity: DiagnosticSeverity = .error) {
    context.diagnose(Diagnostic(node: Syntax(node), message: ControlDiagnostic(message: message, severity: severity)))
}

private func hasAttribute(_ name: String, _ attributes: AttributeListSyntax) -> Bool {
    attributes.contains { element in
        guard let attribute = element.as(AttributeSyntax.self) else { return false }
        return attribute.attributeName.trimmedDescription.split(separator: ".").last == Substring(name)
    }
}

private func isPrivate(_ modifiers: DeclModifierListSyntax) -> Bool {
    modifiers.contains { $0.name.tokenKind == .keyword(.private) && $0.detail == nil }
}

private func isStatic(_ modifiers: DeclModifierListSyntax) -> Bool {
    modifiers.contains { ["static", "class"].contains($0.name.text) }
}

private func literal(_ text: String) -> String {
    StringLiteralExprSyntax(content: text).description
}

private func humanize(_ name: String) -> String {
    var result = ""
    for character in name {
        if character.isUppercase && !result.isEmpty { result += " " }
        result.append(character)
    }
    return result.prefix(1).uppercased() + result.dropFirst()
}

private func description(of declaration: some DeclSyntaxProtocol, name: String, context: some MacroExpansionContext) -> String {
    var lines: [String] = []
    for piece in declaration.leadingTrivia {
        switch piece {
        case .docLineComment(let text):
            lines.append(String(text.dropFirst(3)).trimmingCharacters(in: .whitespaces))
        case .docBlockComment(let text):
            let body = text.dropFirst(3).dropLast(2)
            lines.append(contentsOf: body.split(separator: "\n").map {
                $0.trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "* "))
            })
        default: break
        }
    }
    let text = lines.filter { !$0.isEmpty }.joined(separator: " ")
    if !text.isEmpty { return text }
    diagnose("Add a doc comment describing '\(name)'; using '\(humanize(name))'.", at: declaration, in: context, severity: .warning)
    return humanize(name)
}

private struct Parameter {
    let label: String
    let name: String
    let type: String
    let defaultValue: String
    var declaration: String {
        (label == name ? name : "\(label) \(name)") + ": \(type)" + defaultValue
    }
    var call: String { label == "_" ? "input.\(name)" : "\(label): input.\(name)" }
}

private func parameters(of function: FunctionDeclSyntax, context: some MacroExpansionContext) -> [Parameter]? {
    var result: [Parameter] = []
    for parameter in function.signature.parameterClause.parameters {
        let name = parameter.secondName ?? parameter.firstName
        guard name.text != "_", parameter.ellipsis == nil,
              !parameter.type.trimmedDescription.contains("inout "),
              !parameter.type.is(FunctionTypeSyntax.self), parameter.attributes.isEmpty else {
            diagnose("Control operations require named Codable value parameters (no closures, inout, attributes, or variadics).", at: parameter, in: context)
            return nil
        }
        result.append(Parameter(label: parameter.firstName.trimmedDescription, name: name.trimmedDescription,
                                type: parameter.type.trimmedDescription,
                                defaultValue: parameter.defaultValue.map { " = \($0.value.trimmedDescription)" } ?? ""))
    }
    return result
}

private func validFunction(_ function: FunctionDeclSyntax, query: Bool, context: some MacroExpansionContext) -> Bool {
    guard isPrivate(function.modifiers), !isStatic(function.modifiers) else {
        diagnose("@\(query ? "Query" : "Command") functions must be explicitly private instance methods.", at: function, in: context)
        return false
    }
    guard function.genericParameterClause == nil, function.genericWhereClause == nil else {
        diagnose("Control operations cannot be generic.", at: function, in: context)
        return false
    }
    let isAsync = function.signature.effectSpecifiers?.asyncSpecifier != nil
    if !query && isAsync {
        diagnose("@Command cannot be async; start asynchronous work with task(_:work:).", at: function, in: context)
        return false
    }
    if query && !isAsync && function.signature.effectSpecifiers?.throwsClause != nil {
        diagnose("Synchronous @Query functions must be nonthrowing; projected queries read committed values.", at: function, in: context)
        return false
    }
    return parameters(of: function, context: context) != nil
}

public struct CommandMacro: PeerMacro {
    public static func expansion(of node: AttributeSyntax, providingPeersOf declaration: some DeclSyntaxProtocol, in context: some MacroExpansionContext) throws -> [DeclSyntax] {
        guard let function = declaration.as(FunctionDeclSyntax.self) else {
            diagnose("@Command requires a private synchronous function.", at: declaration, in: context)
            return []
        }
        _ = validFunction(function, query: false, context: context)
        return []
    }
}

public struct QueryMacro: PeerMacro {
    public static func expansion(of node: AttributeSyntax, providingPeersOf declaration: some DeclSyntaxProtocol, in context: some MacroExpansionContext) throws -> [DeclSyntax] {
        if let function = declaration.as(FunctionDeclSyntax.self) {
            _ = validFunction(function, query: true, context: context)
        } else if let variable = declaration.as(VariableDeclSyntax.self) {
            if !isPrivate(variable.modifiers) || isStatic(variable.modifiers) || variable.bindings.count != 1 || variable.bindings.first?.typeAnnotation == nil || variable.bindings.first?.accessorBlock == nil {
                diagnose("@Query requires a private computed instance property with an explicit type.", at: variable, in: context)
            }
        } else {
            diagnose("@Query requires a private computed property or function.", at: declaration, in: context)
        }
        return []
    }
}

private func queryOption(_ attributes: AttributeListSyntax, _ label: String) -> String? {
    for attribute in attributes {
        guard let attribute = attribute.as(AttributeSyntax.self), ["Query", "Command"].contains(attribute.attributeName.trimmedDescription),
              case .argumentList(let arguments) = attribute.arguments,
              let value = arguments.first(where: { $0.label?.text == label })?.expression else { continue }
        if label == "refetch" { return value.as(StringLiteralExprSyntax.self)?.segments.first?.as(StringSegmentSyntax.self)?.content.text }
        return value.trimmedDescription
    }
    return nil
}

private final class TaskKey: SyntaxVisitor {
    var expression: ExprSyntax?
    override func visit(_ node: FunctionCallExprSyntax) -> SyntaxVisitorContinueKind {
        if node.calledExpression.trimmedDescription == "task",
           let key = node.arguments.first(where: { $0.label?.text == "key" }) {
            expression = key.expression
        }
        return .visitChildren
    }
}

private final class InputReferences: SyntaxRewriter {
    let names: Set<String>
    init(_ parameters: [Parameter]) { names = Set(parameters.map(\.name)) }
    override func visit(_ node: DeclReferenceExprSyntax) -> ExprSyntax {
        if names.contains(node.baseName.text) { return ExprSyntax(stringLiteral: "input.\(node.baseName.text)") }
        return ExprSyntax(node)
    }
}

private struct Operation {
    let name: String
    let value: String
    let parameters: [Parameter]
    let description: String
    let isAsync: Bool
    let isCommand: Bool
    let isFunction: Bool
    let isThrowing: Bool
    let isVoid: Bool
    var project: String? = nil
    var projectedParameter: Parameter? = nil
    var refetch: String? = nil
    var taskKey: ExprSyntax? = nil
    var error: String? = nil
    var inputType: String { parameters.isEmpty ? "EmptyInput" : "_\(name)Input" }
    var signature: String { parameters.map(\.declaration).joined(separator: ", ") }
    var inputValue: String {
        parameters.isEmpty ? "EmptyInput()" : "\(inputType)(\(parameters.map { "\($0.name): \($0.name)" }.joined(separator: ", ")))"
    }
    var call: String { "self.\(name)(\(parameters.map(\.call).joined(separator: ", ")))" }
}

public struct ControllableMacro: MemberMacro, ExtensionMacro {
    public static func expansion(of node: AttributeSyntax, providingMembersOf declaration: some DeclGroupSyntax, conformingTo protocols: [TypeSyntax], in context: some MacroExpansionContext) throws -> [DeclSyntax] {
        guard let model = declaration.as(ClassDeclSyntax.self), model.modifiers.contains(where: { $0.name.text == "final" }) else {
            diagnose("@Controllable requires a final @MainActor class.", at: declaration, in: context)
            return []
        }
        guard case .argumentList(let arguments) = node.arguments, let app = arguments.first(where: { $0.label?.text == "app" })?.expression else {
            diagnose("@Controllable requires app: a String.", at: node, in: context)
            return []
        }
        var operations: [Operation] = []
        for member in model.memberBlock.members {
            if let variable = member.decl.as(VariableDeclSyntax.self), hasAttribute("Query", variable.attributes),
               isPrivate(variable.modifiers), !isStatic(variable.modifiers), variable.bindings.count == 1,
               let binding = variable.bindings.first, let name = binding.pattern.as(IdentifierPatternSyntax.self)?.identifier.trimmedDescription,
               let type = binding.typeAnnotation?.type, binding.accessorBlock != nil {
                operations.append(Operation(name: name, value: type.trimmedDescription, parameters: [],
                    description: description(of: variable, name: name, context: context), isAsync: false, isCommand: false, isFunction: false, isThrowing: false, isVoid: false,
                    error: queryOption(variable.attributes, "errors")))
            }
            guard let function = member.decl.as(FunctionDeclSyntax.self) else { continue }
            let command = hasAttribute("Command", function.attributes)
            let query = hasAttribute("Query", function.attributes)
            guard command || query else { continue }
            // Marker macros own signature diagnostics, avoiding duplicate errors here.
            guard isPrivate(function.modifiers), !isStatic(function.modifiers),
                  function.genericParameterClause == nil, function.genericWhereClause == nil,
                  (!command || function.signature.effectSpecifiers?.asyncSpecifier == nil),
                  (command || function.signature.effectSpecifiers?.asyncSpecifier != nil || function.signature.effectSpecifiers?.throwsClause == nil),
                  let params = parameters(of: function, context: context) else { continue }
            let name = function.name.trimmedDescription
            let result = function.signature.returnClause?.type.trimmedDescription ?? "Void"
            let void = ["Void", "()", "Swift.Void"].contains(result)
            if query && void {
                diagnose(function.signature.effectSpecifiers?.asyncSpecifier != nil ? "Async queries must return a ControlSchemaValue." : "Projected queries must return a ControlSchemaValue.", at: function, in: context)
                continue
            }
            let project = queryOption(function.attributes, "project")
            let taskKey = TaskKey(viewMode: .sourceAccurate)
            if command, let body = function.body { taskKey.walk(body) }
            operations.append(Operation(name: name, value: void ? "ControlUnit" : result,
                parameters: project == nil ? params : Array(params.dropFirst()),
                description: description(of: function, name: name, context: context), isAsync: function.signature.effectSpecifiers?.asyncSpecifier != nil, isCommand: command, isFunction: true,
                isThrowing: function.signature.effectSpecifiers?.throwsClause != nil, isVoid: void,
                project: project, projectedParameter: project == nil ? nil : params.first,
                refetch: queryOption(function.attributes, "refetch"), taskKey: taskKey.expression, error: queryOption(function.attributes, "errors")))
        }
        let names = operations.map(\.name)
        guard Set(names).count == names.count else {
            diagnose("Control operation names must be unique; overloads are not supported.", at: model, in: context)
            return []
        }
        let modelName = model.name.trimmedDescription
        var members: [String] = []
        for operation in operations where !operation.parameters.isEmpty {
            let fields = operation.parameters.map { "let \($0.name): \($0.type)" }.joined(separator: "\n")
            let schema = operation.parameters.map { "\(literal($0.name.replacingOccurrences(of: "`", with: ""))): (\($0.type)).controlSchema" }.joined(separator: ", ")
            members.append("""
            private struct \(operation.inputType): ControlSchemaValue {
                \(fields)
                static var controlSchema: JSON { Schema.object([\(schema)]) }
                \(encodingMembers(fields: operation.parameters.map(\.name), access: "").joined(separator: "\n"))
            }
            """)
        }
        var registrations: [String] = []
        var commands: [String] = []
        var queries: [String] = []
        for operation in operations {
            let name = literal(operation.name.replacingOccurrences(of: "`", with: ""))
            let desc = literal(operation.description)
            let value = operation.value
            let effectiveError = operation.error ?? operation.project.flatMap { source in operations.first(where: { $0.name == source })?.error }
            let error = effectiveError.map { ", errors: (\($0)).controlSchema" } ?? ""
            if operation.isCommand {
                let call = "\(operation.isThrowing ? "try " : "")\(operation.call)"
                let body = operation.isVoid ? "\(call); return ControlUnit()" : "return \(call)"
                let preflight = operation.taskKey.map {
                    "if let pending = runtime.pendingTask(\(name), key: \(InputReferences(operation.parameters).rewrite($0).trimmedDescription)) { return pending };"
                } ?? ""
                let captures = operation.taskKey == nil ? "[unowned self]" : "[unowned self, unowned runtime]"
                registrations.append("runtime.registerCommand(\(name), description: \(desc), input: \(operation.inputType).self, output: (\(value)).self\(error)) { \(captures) input in \(preflight) \(body) }")
                commands.append("""
                public func \(operation.name)(\(operation.signature)) throws -> Receipt<\(value)> {
                    try model.control.invoke(\(name), input: \(operation.inputValue), output: (\(value)).self)
                }
                """)
            } else if operation.isAsync {
                registrations.append("runtime.registerAsyncQuery(\(name), description: \(desc), input: \(operation.inputType).self, value: (\(value)).self\(error)) { [unowned self] input in \(operation.isThrowing ? "try " : "")await \(operation.call) }")
                queries.append("""
                public func \(operation.name)(\(operation.signature)) -> Snapshot<AsyncValue<\(value)>> {
                    model.control.readAsync(\(name), input: \(operation.inputValue), value: (\(value)).self)
                }
                """)
                if let refetch = operation.refetch {
                    let refetchName = literal(refetch)
                    registrations.append("runtime.registerCommand(\(refetchName), description: \(literal("Refetch " + operation.name)), input: \(operation.inputType).self, output: TaskRef.self\(error)) { [unowned runtime] input in runtime.refetch(\(name), input: input, value: (\(value)).self) }")
                    commands.append("""
                    public func \(refetch)(\(operation.signature)) throws -> Receipt<TaskRef> {
                        try model.control.invoke(\(refetchName), input: \(operation.inputValue), output: TaskRef.self)
                    }
                    """)
                } else {
                    let suffix = operation.name.prefix(1).uppercased() + operation.name.dropFirst()
                    members.append("""
                    private func refetch\(suffix)(\(operation.signature)) -> TaskRef {
                        control.refetch(\(name), input: \(operation.inputValue), value: (\(value)).self)
                    }
                    """)
                }
            } else if operation.isFunction {
                let projectedValue = operation.project == nil ? value : "AsyncValue<\(value)>"
                let read: String
                if let source = operation.project, let parameter = operation.projectedParameter {
                    let sourceArguments = operation.parameters.map { "\($0.label == "_" ? "" : "\($0.label): ")input.\($0.name)" }.joined(separator: ", ")
                    let projectedArguments = ([parameter.label == "_" ? "value" : "\(parameter.label): value"] + operation.parameters.map(\.call)).joined(separator: ", ")
                    read = "self.queries.\(source)(\(sourceArguments)).value.map { value in self.\(operation.name)(\(projectedArguments)) }"
                } else { read = operation.call }
                registrations.append("runtime.registerProjectedQuery(\(name), description: \(desc), input: \(operation.inputType).self, value: (\(projectedValue)).self\(error)) { [unowned self] input in \(read) }")
                queries.append("""
                public func \(operation.name)(\(operation.signature)) -> Snapshot<\(projectedValue)> {
                    model.control.readProjected(\(name), input: \(operation.inputValue), value: (\(projectedValue)).self)
                }
                """)
            } else {
                registrations.append("runtime.registerQuery(\(name), description: \(desc)\(error)) { [unowned self] in self.\(operation.name) }")
                queries.append("public var \(operation.name): Snapshot<\(value)> { model.control.read(\(name), as: (\(value)).self) }")
            }
        }
        members.append("""
        @ObservationIgnored private var _appControl: AppControl? = nil
        """)
        let defaultError = arguments.first(where: { $0.label?.text == "errors" }).map { ", errors: (\($0.expression.trimmedDescription)).controlSchema" } ?? ""
        members.append("""
        public var control: AppControl {
            if let runtime = _appControl { return runtime }
            let runtime = AppControl(app: \(app.trimmedDescription)\(defaultError))
            _appControl = runtime
            \(registrations.joined(separator: "\n"))
            return runtime
        }
        """)
        members.append("""
        @MainActor public struct Commands {
            fileprivate unowned let model: \(modelName)
            fileprivate init(model: \(modelName)) { self.model = model }
            \(commands.joined(separator: "\n"))
        }
        """)
        members.append("""
        @MainActor public struct Queries {
            fileprivate unowned let model: \(modelName)
            fileprivate init(model: \(modelName)) { self.model = model }
            public var tasks: Snapshot<[ControlTask]> { model.control.tasks }
            \(queries.joined(separator: "\n"))
        }
        """)
        members.append("public var commands: Commands { Commands(model: self) }")
        members.append("public var queries: Queries { Queries(model: self) }")
        members.append("""
        private func task(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil, work: @escaping @MainActor (ControlTaskContext) async throws -> Void, rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
            control.task(name, key: key, optimistic: optimistic, work: work, rollback: rollback)
        }
        """)
        members.append("""
        private func task<Result: Encodable & Sendable>(_ name: String? = nil, key: String? = nil, optimistic: OptimisticPatch? = nil, work: @escaping @MainActor (ControlTaskContext) async throws -> Result, rollback: @escaping @MainActor () -> Void = {}) -> TaskRef {
            control.task(name, key: key, optimistic: optimistic, work: work, rollback: rollback)
        }
        """)
        return members.map { DeclSyntax(stringLiteral: $0) }
    }

    public static func expansion(of node: AttributeSyntax, attachedTo declaration: some DeclGroupSyntax, providingExtensionsOf type: some TypeSyntaxProtocol, conformingTo protocols: [TypeSyntax], in context: some MacroExpansionContext) throws -> [ExtensionDeclSyntax] {
        guard declaration.is(ClassDeclSyntax.self) else { return [] }
        return [try ExtensionDeclSyntax("extension \(type): ControlModel {}")]
    }
}

private func encodingMembers(fields: [String], access: String) -> [String] {
    let keys: String
    if fields.isEmpty {
        keys = """
        private struct CodingKeys: CodingKey {
            let stringValue: String
            var intValue: Int? { nil }
            init?(stringValue: String) { self.stringValue = stringValue }
            init?(intValue: Int) { return nil }
        }
        """
    } else {
        keys = "private enum CodingKeys: String, CodingKey { case \(fields.joined(separator: ", ")) }"
    }
    let writes = fields.map { "try container.encode(self.\($0), forKey: .\($0))" }.joined(separator: "\n")
    let encoder = """
    \(access)func encode(to encoder: any Encoder) throws {
        \(fields.isEmpty ? "let" : "var") container = encoder.container(keyedBy: CodingKeys.self)
        \(fields.isEmpty ? "_ = container" : writes)
    }
    """
    return [keys, encoder]
}

public struct ControlSchemaMacro: MemberMacro, ExtensionMacro {
    public static func expansion(of node: AttributeSyntax, providingMembersOf declaration: some DeclGroupSyntax, conformingTo protocols: [TypeSyntax], in context: some MacroExpansionContext) throws -> [DeclSyntax] {
        let schema: String
        var additionalMembers: [String] = []
        if let structure = declaration.as(StructDeclSyntax.self) {
            var fields: [(String, String)] = []
            for member in structure.memberBlock.members {
                guard let variable = member.decl.as(VariableDeclSyntax.self), !isStatic(variable.modifiers) else { continue }
                var inferredType: String?
                var reversed: [(String, String)] = []
                for binding in variable.bindings.reversed() {
                    if let type = binding.typeAnnotation?.type { inferredType = type.trimmedDescription }
                    if binding.accessorBlock != nil { continue }
                    guard let identifier = binding.pattern.as(IdentifierPatternSyntax.self), let type = inferredType else {
                        diagnose("@ControlSchema stored properties require named bindings and explicit types.", at: binding, in: context)
                        return []
                    }
                    reversed.append((identifier.identifier.text, type))
                }
                fields.append(contentsOf: reversed.reversed())
            }
            let entries = fields.map { "\(literal($0.0)): (\($0.1)).controlSchema" }.joined(separator: ", ")
            schema = "Schema.object([\(entries.isEmpty ? ":" : entries)])"
            let hasCustomKeys = structure.memberBlock.members.contains {
                if let enumeration = $0.decl.as(EnumDeclSyntax.self) { return enumeration.name.text == "CodingKeys" }
                if let structure = $0.decl.as(StructDeclSyntax.self) { return structure.name.text == "CodingKeys" }
                return false
            }
            let hasCustomEncoder = structure.memberBlock.members.contains {
                guard let function = $0.decl.as(FunctionDeclSyntax.self) else { return false }
                return function.name.text == "encode" && function.signature.parameterClause.parameters.first?.firstName.text == "to"
            }
            guard !hasCustomKeys && !hasCustomEncoder else {
                diagnose("@ControlSchema requires synthesized Codable. Custom codecs must declare ControlSchemaValue explicitly.", at: structure, in: context)
                return []
            }
            additionalMembers = encodingMembers(fields: fields.map { "`\($0.0)`" }, access: "public ")
        } else if let enumeration = declaration.as(EnumDeclSyntax.self) {
            guard !enumeration.memberBlock.members.contains(where: {
                $0.decl.as(FunctionDeclSyntax.self)?.name.text == "encode"
            }) else {
                diagnose("@ControlSchema requires synthesized Codable. Custom codecs must declare ControlSchemaValue explicitly.", at: enumeration, in: context)
                return []
            }
            guard enumeration.inheritanceClause?.inheritedTypes.contains(where: { ["String", "Swift.String"].contains($0.type.trimmedDescription) }) == true else {
                diagnose("@ControlSchema enums must have String raw values.", at: enumeration, in: context)
                return []
            }
            var values: [String] = []
            for member in enumeration.memberBlock.members {
                guard let cases = member.decl.as(EnumCaseDeclSyntax.self) else { continue }
                for element in cases.elements {
                    guard element.parameterClause == nil else {
                        diagnose("@ControlSchema enums cannot have associated values.", at: element, in: context)
                        return []
                    }
                    if let value = element.rawValue?.value {
                        guard value.is(StringLiteralExprSyntax.self) else {
                            diagnose("@ControlSchema enum raw values must be string literals.", at: value, in: context)
                            return []
                        }
                        values.append(value.trimmedDescription)
                    } else { values.append(literal(element.name.text)) }
                }
            }
            schema = "Schema.enumeration([\(values.joined(separator: ", "))])"
        } else {
            diagnose("@ControlSchema supports Codable structs and String enums.", at: declaration, in: context)
            return []
        }
        return ([DeclSyntax(stringLiteral: "public static var controlSchema: JSON { \(schema) }")]
            + additionalMembers.map { DeclSyntax(stringLiteral: $0) })
    }

    public static func expansion(of node: AttributeSyntax, attachedTo declaration: some DeclGroupSyntax, providingExtensionsOf type: some TypeSyntaxProtocol, conformingTo protocols: [TypeSyntax], in context: some MacroExpansionContext) throws -> [ExtensionDeclSyntax] {
        guard declaration.is(StructDeclSyntax.self) || declaration.is(EnumDeclSyntax.self) else { return [] }
        return [try ExtensionDeclSyntax("extension \(type): ControlSchemaValue {}")]
    }
}

@main
struct AppControlPlugin: CompilerPlugin {
    let providingMacros: [Macro.Type] = [ControllableMacro.self, QueryMacro.self, CommandMacro.self, ControlSchemaMacro.self]
}
