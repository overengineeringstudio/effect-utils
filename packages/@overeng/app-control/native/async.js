// Generated file - DO NOT EDIT
// Source: async.js.genie.ts
// Generated from packages/@overeng/app-control/src/async.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:25e911afc96e18ed2c8b957444a743a246db79d8feaf020f7694007ff8c79492
// packages/@overeng/app-control/src/async.ts
import { ControlError, jsonEquals } from "./protocol.js";
import { documentSchema, parseSync, standard } from "./schema.js";
var field = ({ value, key }) => {
  try {
    return value !== null && typeof value === "object" ? Reflect.get(value, key) : undefined;
  } catch {
    return;
  }
};
var errorTag = (value) => field({ value, key: "_tag" }) ?? field({ value, key: "tag" });
var asyncError = (error, errors) => {
  try {
    return declaredAsyncError({ error, errors });
  } catch {
    return { tag: "TaskFailed", message: errorMessage(error) };
  }
};
var errorMessage = (error) => {
  const message = field({ value: error, key: "message" });
  if (typeof message === "string")
    return message;
  try {
    return String(error);
  } catch {
    return "Unknown task failure";
  }
};
var declaredAsyncError = ({
  error,
  errors
}) => {
  const rawData = typeof field({ value: error, key: "_tag" }) === "string" ? undefined : field({ value: error, key: "data" });
  const data = errors !== undefined ? parseSync(errors, rawData === undefined ? error : rawData) : rawData;
  const tag = errors !== undefined ? errorTag(data) : errorTag(error);
  const message = field({ value: error, key: "message" }) ?? field({ value: data, key: "message" });
  if (errors !== undefined && typeof tag !== "string")
    throw new ControlError("InvalidInput", "Declared errors must be tagged objects", -32602);
  if (errors !== undefined && rawData !== undefined && errorTag(error) !== tag)
    throw new ControlError("InvalidInput", "Error tag does not match error.data", -32602);
  return {
    tag: typeof tag === "string" ? tag : "TaskFailed",
    message: typeof message === "string" ? message : String(error),
    ...data !== undefined ? { data } : {}
  };
};
var nested = ({
  document,
  pointer
}) => {
  const visit = (value) => {
    if (Array.isArray(value) === true)
      return value.map(visit);
    if (value !== null && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, child]) => [
        key,
        key === "$ref" && typeof child === "string" && child.startsWith("#/") === true ? `#${pointer}${child.slice(1)}` : visit(child)
      ]));
    return value;
  };
  return visit(document);
};
var asyncErrorSchema = (errors) => {
  const declared = {
    type: "object",
    additionalProperties: false,
    properties: {
      tag: { type: "string" },
      message: { type: "string" },
      data: errors !== undefined ? nested({ document: errors.jsonSchema(), pointer: "/anyOf/0/properties/data" }) : {}
    },
    required: errors !== undefined ? ["tag", "message", "data"] : ["tag", "message"]
  };
  const schema = documentSchema(errors === undefined ? declared : {
    anyOf: [
      declared,
      {
        type: "object",
        additionalProperties: false,
        properties: { tag: { const: "TaskFailed" }, message: { type: "string" } },
        required: ["tag", "message"]
      }
    ]
  });
  return standard({
    "~standard": {
      version: 1,
      vendor: "appctl-errors",
      validate(value) {
        try {
          const parsed = parseSync(schema, value);
          if (parsed.tag !== "TaskFailed" || parsed.data !== undefined)
            declaredAsyncError({ error: parsed, errors });
          return { value: parsed };
        } catch (error) {
          return { issues: [{ message: String(error) }] };
        }
      }
    }
  }, schema.jsonSchema());
};
var AsyncValue = (value, errors) => {
  const errorSchema = asyncErrorSchema(errors);
  const variants = [
    {
      type: "object",
      additionalProperties: false,
      properties: { _tag: { const: "Loading" }, stale: { const: false } },
      required: ["_tag", "stale"]
    },
    {
      type: "object",
      additionalProperties: false,
      properties: {
        _tag: { const: "Loading" },
        stale: { const: true },
        value: nested({ document: value.jsonSchema(), pointer: "/oneOf/1/properties/value" }),
        error: nested({ document: errorSchema.jsonSchema(), pointer: "/oneOf/1/properties/error" })
      },
      required: ["_tag", "stale", "value"]
    },
    {
      type: "object",
      additionalProperties: false,
      properties: {
        _tag: { const: "Success" },
        stale: { const: false },
        value: nested({ document: value.jsonSchema(), pointer: "/oneOf/2/properties/value" })
      },
      required: ["_tag", "stale", "value"]
    },
    {
      type: "object",
      additionalProperties: false,
      properties: {
        _tag: { const: "Failure" },
        stale: { const: false },
        error: nested({ document: errorSchema.jsonSchema(), pointer: "/oneOf/3/properties/error" })
      },
      required: ["_tag", "stale", "error"]
    },
    {
      type: "object",
      additionalProperties: false,
      properties: {
        _tag: { const: "Failure" },
        stale: { const: true },
        error: nested({ document: errorSchema.jsonSchema(), pointer: "/oneOf/4/properties/error" }),
        value: nested({ document: value.jsonSchema(), pointer: "/oneOf/4/properties/value" })
      },
      required: ["_tag", "stale", "error", "value"]
    }
  ];
  const schema = documentSchema({ oneOf: variants });
  return standard({
    "~standard": {
      version: 1,
      vendor: "appctl-async",
      validate(raw) {
        try {
          const parsed = parseSync(schema, raw);
          if ("error" in parsed && parsed.error !== undefined)
            parseSync(errorSchema, parsed.error);
          if ("value" in parsed)
            parseSync(value, parsed.value);
          return { value: parsed };
        } catch (error) {
          return { issues: [{ message: String(error) }] };
        }
      }
    }
  }, schema.jsonSchema());
};
var asyncQuery = (input, value, load, options = {}) => ({
  kind: "async",
  input,
  schema: AsyncValue(value, options.errors),
  valueSchema: value,
  load,
  ...options.errors !== undefined ? { errors: options.errors } : {},
  ...options.refetch !== undefined ? { refetch: options.refetch } : {},
  ...options.description !== undefined ? { description: options.description } : {}
});
var projectedQuery = (sources, select, options = {}) => {
  const declarations = Object.values(sources);
  const first = declarations[0];
  if (first === undefined)
    throw new ControlError("InvalidInput", "A projected query needs at least one async source", -32602);
  if (declarations.some((source) => jsonEquals(source.input.jsonSchema(), first.input.jsonSchema()) === false) === true)
    throw new ControlError("InvalidInput", "Projected query sources must share an input schema", -32602);
  const input = first.input;
  const value = options.value ?? first.valueSchema;
  const errors = options.errors ?? combineErrors(declarations.map((source) => source.errors));
  return {
    kind: "projected",
    input,
    schema: AsyncValue(value, errors),
    valueSchema: value,
    sources,
    ...errors !== undefined ? { errors } : {},
    ...options.description !== undefined ? { description: options.description } : {},
    project(appState, states, sourceInput) {
      const entries = Object.keys(sources).map((name) => {
        const source = states[name];
        if (source === undefined)
          throw new ControlError("InternalError", `Missing projected source: ${name}`, -32603);
        return [name, source];
      });
      const failure = entries.map(([, sourceState]) => sourceState).find((sourceState) => sourceState._tag === "Failure");
      const failureError = failure !== undefined ? options.errors !== undefined ? asyncError(failure.error, options.errors) : failure.error : undefined;
      if (entries.some(([, sourceState]) => !("value" in sourceState)) === true)
        return failure !== undefined ? { _tag: "Failure", stale: false, error: failureError } : { _tag: "Loading", stale: false };
      const values = Object.fromEntries(entries.map(([name, sourceState]) => [
        name,
        "value" in sourceState ? sourceState.value : undefined
      ]));
      const projected = select(appState, values, sourceInput);
      if (failure !== undefined)
        return { _tag: "Failure", stale: true, error: failureError, value: projected };
      const loading = entries.map(([, sourceState]) => sourceState).filter((sourceState) => sourceState._tag === "Loading");
      if (loading.length > 0) {
        const error = loading.find((sourceState) => sourceState.stale === true && sourceState.error !== undefined);
        return {
          _tag: "Loading",
          stale: true,
          value: projected,
          ...error?.stale === true && error.error !== undefined ? {
            error: options.errors !== undefined ? asyncError(error.error, options.errors) : error.error
          } : {}
        };
      }
      return { _tag: "Success", stale: false, value: projected };
    }
  };
};
var combineErrors = (schemas) => {
  if (schemas.length === 0 || schemas.some((schema) => schema === undefined) === true)
    return;
  if (schemas.length === 1)
    return schemas[0];
  return documentSchema({
    anyOf: schemas.map((schema, index) => nested({ document: schema.jsonSchema(), pointer: `/anyOf/${index}` }))
  });
};
export {
  AsyncValue,
  asyncError,
  asyncErrorSchema,
  asyncQuery,
  combineErrors,
  projectedQuery
};
