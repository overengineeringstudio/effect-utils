// Generated file - DO NOT EDIT
// Source: schema.js.genie.ts
// Generated from packages/@overeng/app-control/src/schema.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:3fb38ccae867819e26b5ba69ad016dbeb7ba03a6ca483b6853d44c80f7e44fdd
// packages/@overeng/app-control/src/schema.ts
import { ControlError, validateDocument } from "./protocol.js";
var dialect = "https://json-schema.org/draft/2020-12/schema";
var emptyDocument = {
  $schema: dialect,
  type: "object",
  properties: {},
  additionalProperties: false
};
var nullDocument = { $schema: dialect, type: "null" };
var taskRefDocument = {
  $schema: dialect,
  title: "TaskRef",
  type: "object",
  additionalProperties: false,
  properties: { id: { type: "integer", minimum: 1 }, name: { type: "string", minLength: 1 } },
  required: ["id", "name"]
};
var standard = (schema, emit) => {
  const document = { $schema: dialect, ...typeof emit === "function" ? emit() : emit };
  return { "~standard": schema["~standard"], jsonSchema: () => document };
};
var documentSchema = (document) => standard({
  "~standard": {
    version: 1,
    vendor: "appctl-json-schema",
    validate: (value) => {
      try {
        return { value: validateDocument(document, value) };
      } catch (error) {
        return { issues: [{ message: String(error) }] };
      }
    }
  }
}, document);
var Empty = documentSchema(emptyDocument);
var Null = documentSchema(nullDocument);
var TaskRef = documentSchema(taskRefDocument);
var effectSchemas = (api) => (schema) => {
  const validator = api.toStandardSchemaV1(schema);
  return standard(validator, () => {
    const document = api.toJsonSchemaDocument(schema, {
      referencePolicy: () => {
        return;
      },
      generateDescriptions: true
    });
    const root = document.schema;
    const empty = "fields" in schema && typeof schema.fields === "object" && schema.fields !== null && Object.keys(schema.fields).length === 0;
    const normalized = empty === true ? {
      ...Object.fromEntries(Object.entries(root).filter(([key]) => key !== "not")),
      ...emptyDocument
    } : root;
    return {
      ...normalized,
      $schema: dialect,
      ...Object.keys(document.definitions).length > 0 ? { $defs: document.definitions } : {}
    };
  });
};
var parse = async (schema, value) => {
  validateDocument(schema.jsonSchema(), value);
  const parsed = await schema["~standard"].validate(value);
  if (parsed.issues !== undefined)
    throw new ControlError("InvalidInput", parsed.issues.map((issue) => issue.message).join("; "), -32602);
  return parsed.value;
};
var parseSync = (schema, value) => {
  validateDocument(schema.jsonSchema(), value);
  const parsed = schema["~standard"].validate(value);
  if ("then" in parsed)
    throw new ControlError("InternalError", "Query schemas must validate synchronously", -32603);
  if (parsed.issues !== undefined)
    throw new ControlError("InvalidInput", parsed.issues.map((issue) => issue.message).join("; "), -32602);
  return parsed.value;
};
var description = (name, schema, explicit, warn = console.warn) => {
  const annotated = schema.jsonSchema().description;
  if (explicit !== undefined && explicit.trim() !== "")
    return explicit;
  if (typeof annotated === "string" && annotated.trim() !== "")
    return annotated;
  const humanized = name.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/[._-]+/g, " ");
  warn(`appctl: ${name} has no description annotation; using humanized name`);
  return `${humanized[0]?.toUpperCase() ?? ""}${humanized.slice(1)}.`;
};
export {
  Empty,
  Null,
  TaskRef,
  description,
  documentSchema,
  effectSchemas,
  emptyDocument,
  nullDocument,
  parse,
  parseSync,
  standard,
  taskRefDocument
};
