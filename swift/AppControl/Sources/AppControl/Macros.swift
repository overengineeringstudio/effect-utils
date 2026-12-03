/// Derives revisioned query and command handles from private domain operations.
@attached(member, names: arbitrary)
@attached(extension, conformances: ControlModel)
public macro Controllable(app: String, errors: (any ControlFailure.Type)? = nil) = #externalMacro(module: "AppControlMacros", type: "ControllableMacro")

/// Exposes a private computed property, synchronous projection, or asynchronous function as a query.
/// Synchronous functions must be nonthrowing and return their complete projected value.
@attached(peer)
public macro Query(project: Any? = nil, refetch: String? = nil, errors: (any ControlFailure.Type)? = nil) = #externalMacro(module: "AppControlMacros", type: "QueryMacro")

/// Exposes a private synchronous function through a revisioned command handle.
@attached(peer)
public macro Command(errors: (any ControlFailure.Type)? = nil) = #externalMacro(module: "AppControlMacros", type: "CommandMacro")

/// Derives an exact object or string-enumeration schema from a Codable value.
@attached(member, names: named(controlSchema), named(CodingKeys), named(encode))
@attached(extension, conformances: ControlSchemaValue)
public macro ControlSchema() = #externalMacro(module: "AppControlMacros", type: "ControlSchemaMacro")
