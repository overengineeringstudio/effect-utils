// Generated file - DO NOT EDIT
// Source: protocol.js.genie.ts
// Generated from packages/@overeng/app-control/src/protocol.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:4d2c710cf360369f52c230d5f962310ee00598d3af403acd4fab415dda863c4b
// packages/@overeng/app-control/src/protocol.ts
import { Ajv2020 } from "ajv/dist/2020.js";
import { Schema } from "effect";
var Build = Schema.Struct({ machineVersion: Schema.String, displayVersion: Schema.String });
var RpcRequest = Schema.Struct({
  jsonrpc: Schema.Literal("2.0"),
  id: Schema.Union([Schema.String, Schema.Finite]),
  method: Schema.String,
  params: Schema.optional(Schema.Unknown)
});
var StructuredError = Schema.Struct({
  tag: Schema.String,
  message: Schema.String,
  data: Schema.optional(Schema.Unknown)
});
var RpcError = Schema.Struct({
  code: Schema.Finite,
  message: Schema.String,
  data: StructuredError
});
var RpcResponse = Schema.Union([
  Schema.Struct({
    jsonrpc: Schema.Literal("2.0"),
    id: Schema.Union([Schema.String, Schema.Finite, Schema.Null]),
    result: Schema.Unknown
  }),
  Schema.Struct({
    jsonrpc: Schema.Literal("2.0"),
    id: Schema.Union([Schema.String, Schema.Finite, Schema.Null]),
    error: RpcError
  })
]);
var Predicate = Schema.Struct({
  pointer: Schema.String,
  op: Schema.Literals(["equals", "gte", "lte", "contains", "exists"]),
  value: Schema.optional(Schema.Unknown)
});
var OpParams = Schema.Struct({
  name: Schema.String,
  input: Schema.optional(Schema.Unknown)
});
var WaitParams = Schema.Struct({
  query: Schema.String,
  input: Schema.optional(Schema.Unknown),
  predicate: Predicate,
  timeoutMs: Schema.optional(Schema.Finite)
});
var ScreenshotParams = Schema.Struct({ selector: Schema.optional(Schema.String) });
var Screenshot = Schema.Union([
  Schema.Struct({ base64: Schema.String }),
  Schema.Struct({ path: Schema.String })
]);
var Registration = Schema.Struct({
  app: Schema.String,
  instanceId: Schema.String,
  build: Build,
  platform: Schema.String,
  protocolVersion: Schema.Literal(3),
  uiAttach: Schema.optional(Schema.Struct({ endpoint: Schema.String, targetId: Schema.String }))
});
var Discovery = Schema.Struct({ port: Schema.Finite, token: Schema.String });

class ControlError extends Error {
  tag;
  code;
  data;
  constructor(tag, message, code = -32000, data) {
    super(message);
    this.tag = tag;
    this.code = code;
    if (data !== undefined)
      this.data = data;
  }
}
var decode = (schema, value) => {
  try {
    return Schema.decodeUnknownSync(schema)(value);
  } catch (error) {
    throw new ControlError("InvalidInput", String(error), -32602);
  }
};
var parseRequest = (text) => {
  try {
    return decode(RpcRequest, JSON.parse(text));
  } catch (error) {
    if (error instanceof SyntaxError)
      throw new ControlError("ParseError", error.message, -32700);
    if (error instanceof ControlError)
      throw new ControlError("InvalidRequest", error.message, -32600);
    throw error;
  }
};
var failure = (id, error) => {
  const tag = error !== null && typeof error === "object" && "tag" in error && typeof error.tag === "string" ? error.tag : "InternalError";
  const message = error !== null && typeof error === "object" && "message" in error && typeof error.message === "string" ? error.message : String(error);
  const data = error !== null && typeof error === "object" && "data" in error ? error.data : undefined;
  return {
    jsonrpc: "2.0",
    id,
    error: {
      code: error instanceof ControlError ? error.code : -32603,
      message,
      data: { tag, message, ...data !== undefined ? { data } : {} }
    }
  };
};
var result = (response) => {
  const value = decode(RpcResponse, response);
  if ("error" in value)
    throw new ControlError(value.error.data.tag, value.error.message, value.error.code, value.error.data.data);
  return value.result;
};
var validator = new Ajv2020({ strict: false, validateFormats: false, addUsedSchema: false });
var validateDocument = (document, value) => {
  try {
    const validate = validator.compile(document);
    if (validate(value) === false)
      throw new ControlError("InvalidInput", validator.errorsText(validate.errors), -32602);
    return value;
  } catch (error) {
    if (error instanceof ControlError)
      throw error;
    throw new ControlError("InvalidInput", String(error), -32602);
  }
};
var jsonEquals = (left, right) => {
  if (left === right)
    return true;
  if (left === null || right === null || typeof left !== "object" || typeof right !== "object")
    return false;
  if (Array.isArray(left) !== Array.isArray(right))
    return false;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) => Object.hasOwn(right, key) && jsonEquals(Reflect.get(left, key), Reflect.get(right, key)));
};
var matches = (value, predicate) => {
  if (predicate.pointer !== "" && predicate.pointer.startsWith("/") === false)
    throw new ControlError("InvalidInput", "JSON pointer must be empty or begin with /", -32602);
  let selected = value;
  for (const key of predicate.pointer === "" ? [] : predicate.pointer.slice(1).split("/").map((part) => part.replace(/~1/g, "/").replace(/~0/g, "~"))) {
    if (selected === null || typeof selected !== "object" || Object.hasOwn(selected, key) === false) {
      selected = undefined;
      break;
    }
    selected = Reflect.get(selected, key);
  }
  switch (predicate.op) {
    case "exists":
      return selected !== undefined === (predicate.value ?? true);
    case "equals":
      return jsonEquals(selected, predicate.value);
    case "gte":
      return typeof selected === "number" && typeof predicate.value === "number" && selected >= predicate.value;
    case "lte":
      return typeof selected === "number" && typeof predicate.value === "number" && selected <= predicate.value;
    case "contains":
      return typeof selected === "string" && typeof predicate.value === "string" ? selected.includes(predicate.value) : Array.isArray(selected) && selected.some((item) => jsonEquals(item, predicate.value));
  }
};
export {
  Build,
  ControlError,
  Discovery,
  OpParams,
  Predicate,
  Registration,
  RpcError,
  RpcRequest,
  RpcResponse,
  Screenshot,
  ScreenshotParams,
  StructuredError,
  WaitParams,
  decode,
  failure,
  jsonEquals,
  matches,
  parseRequest,
  result,
  validateDocument
};
