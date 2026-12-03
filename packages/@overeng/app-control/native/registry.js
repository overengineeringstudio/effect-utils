// Generated file - DO NOT EDIT
// Source: registry.js.genie.ts
// Generated from packages/@overeng/app-control/src/registry.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:3c69048ae7b9d62c3ac74156651831b17fb8031f69d381e7e3d6984cc679183b
// packages/@overeng/app-control/src/registry.ts
import { Schema } from "effect";
import { asyncError } from "./async.js";
import {
  ControlError,
  OpParams,
  Screenshot,
  ScreenshotParams,
  WaitParams,
  decode,
  failure,
  matches,
  parseRequest,
  validateDocument
} from "./protocol.js";
import { Empty, description, parse } from "./schema.js";
var canonical = (value) => {
  if (Array.isArray(value) === true)
    return `[${value.map(canonical).join(",")}]`;
  if (value !== null && typeof value === "object")
    return `{${Object.keys(value).filter((key) => Reflect.get(value, key) !== undefined).toSorted().map((key) => `${JSON.stringify(key)}:${canonical(Reflect.get(value, key))}`).join(",")}}`;
  return JSON.stringify(value) ?? "null";
};
var describeHash = (value) => {
  let hash = 14695981039346656037n;
  for (const byte of new TextEncoder().encode(canonical(value)))
    hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 1099511628211n);
  return hash.toString(16).padStart(16, "0").slice(0, 12);
};
var exampleInput = ({
  schema,
  root = schema
}) => {
  if (Array.isArray(schema.examples) === true && schema.examples.length > 0)
    return schema.examples[0];
  if ("default" in schema)
    return schema.default;
  if (typeof schema.$ref === "string" && schema.$ref.startsWith("#/$defs/") === true) {
    if (root.$defs === null || typeof root.$defs !== "object")
      throw new ControlError("InvalidInput", "Missing schema definitions", -32602);
    const referenced = Reflect.get(root.$defs, schema.$ref.slice(8));
    if (referenced === null || typeof referenced !== "object")
      throw new ControlError("InvalidInput", "Unresolved schema reference", -32602);
    return exampleInput({ schema: referenced, root });
  }
  if ("const" in schema)
    return schema.const;
  if (Array.isArray(schema.enum) === true)
    return schema.enum[0];
  if (Array.isArray(schema.anyOf) === true)
    return exampleInput({ schema: schema.anyOf[0], root });
  if (schema.type === "string")
    return "example";
  if (schema.type === "boolean")
    return true;
  if (schema.type === "null")
    return null;
  if (schema.type === "number" || schema.type === "integer") {
    let minimum = -Infinity, maximum = Infinity;
    let exclusiveMinimum = -Infinity, exclusiveMaximum = Infinity;
    const constraints = [schema];
    while (constraints.length > 0) {
      const constraint = constraints.pop();
      if (typeof constraint.minimum === "number")
        minimum = Math.max(minimum, constraint.minimum);
      if (typeof constraint.maximum === "number")
        maximum = Math.min(maximum, constraint.maximum);
      if (typeof constraint.exclusiveMinimum === "number")
        exclusiveMinimum = Math.max(exclusiveMinimum, constraint.exclusiveMinimum);
      if (typeof constraint.exclusiveMaximum === "number")
        exclusiveMaximum = Math.min(exclusiveMaximum, constraint.exclusiveMaximum);
      if (Array.isArray(constraint.allOf) === true) {
        for (const part of constraint.allOf)
          if (part !== null && typeof part === "object")
            constraints.push(part);
      }
    }
    const boundLow = Math.max(minimum, exclusiveMinimum);
    const boundHigh = Math.min(maximum, exclusiveMaximum);
    if (schema.type === "integer") {
      const lower = Math.ceil(boundLow) + (boundLow === exclusiveMinimum && Number.isInteger(boundLow) === true ? 1 : 0);
      const upper = Math.floor(boundHigh) - (boundHigh === exclusiveMaximum && Number.isInteger(boundHigh) === true ? 1 : 0);
      return Math.min(Math.max(0, lower), upper);
    }
    if (Number.isFinite(boundLow) === true && boundLow !== exclusiveMinimum)
      return boundLow;
    if (Number.isFinite(boundHigh) === true && boundHigh !== exclusiveMaximum)
      return boundHigh;
    if (Number.isFinite(boundLow) === true && Number.isFinite(boundHigh) === true)
      return boundLow / 2 + boundHigh / 2;
    if (Number.isFinite(boundLow) === true)
      return boundLow + Math.max(1, Math.abs(boundLow) * Number.EPSILON);
    if (Number.isFinite(boundHigh) === true)
      return boundHigh - Math.max(1, Math.abs(boundHigh) * Number.EPSILON);
    return 0;
  }
  if (schema.type === "array")
    return [];
  if (schema.properties !== null && typeof schema.properties === "object")
    return Object.fromEntries(Object.entries(schema.properties).map(([name, value]) => [
      name,
      exampleInput({ schema: value, root })
    ]));
  return {};
};

class Control {
  operations = new Map;
  capabilities = new Map;
  features = new Set;
  listeners = new Set;
  logRing = [];
  sequence = 0;
  pushSources = 0;
  identityInput;
  options;
  constructor(identityInput, options = {}) {
    this.identityInput = identityInput;
    this.options = options;
  }
  get identity() {
    const { app, build } = this.describe();
    return { app, build };
  }
  register({
    kind,
    name,
    spec,
    handler,
    effect
  }) {
    if (this.operations.has(name) === true)
      throw new ControlError("DuplicateOperation", name);
    const schema = spec.input ?? Empty;
    const input = schema.jsonSchema(), output = spec.output.jsonSchema();
    const example = exampleInput({ schema: input });
    validateDocument(input, example);
    this.operations.set(name, {
      name,
      kind,
      description: description(name, schema, spec.description, this.options.warn),
      effect,
      input,
      output,
      ...spec.errors !== undefined ? { errors: spec.errors.jsonSchema() } : {},
      ...spec.refetches !== undefined ? { refetches: spec.refetches } : {},
      ...spec.key !== undefined ? { key: spec.key } : {},
      examples: [{ input: example }],
      run: async (raw) => {
        const parsedInput = await parse(schema, raw);
        let value;
        try {
          value = await handler(parsedInput);
        } catch (error) {
          if (spec.errors === undefined || error instanceof ControlError)
            throw error;
          const structured = asyncError(error, spec.errors);
          throw new ControlError(structured.tag, structured.message, -32000, structured.data);
        }
        return parse(spec.output, value);
      }
    });
    return this;
  }
  query(name, spec, handler) {
    return this.register({ kind: "query", name, spec, handler, effect: "read" });
  }
  action(name, spec, handler) {
    return this.register({ kind: "command", name, spec, handler, effect: spec.effect });
  }
  changed() {
    for (const listener of this.listeners)
      listener();
  }
  subscribe(listener) {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }
  observe(subscribe) {
    const unsubscribe = subscribe(() => this.changed());
    this.pushSources++;
    let disposed = false;
    return {
      dispose: () => {
        if (disposed === false) {
          disposed = true;
          this.pushSources--;
          unsubscribe();
        }
      }
    };
  }
  feature(name) {
    this.features.add(name);
    return this;
  }
  capability(name, handler) {
    this.capabilities.set(name, handler);
    this.features.add(name === "screenshot" ? "app.screenshot" : name);
    return this;
  }
  expose(transport) {
    return transport.expose(this);
  }
  describe() {
    const ops = [...this.operations.values()].map(({ run: _run, ...op }) => op).toSorted((a, b) => a.name.localeCompare(b.name));
    const displayVersion = this.identityInput.build?.displayVersion ?? this.identityInput.app;
    const document = {
      app: this.identityInput.app,
      build: { displayVersion },
      protocolVersion: 3,
      ops,
      capabilities: [...this.features].toSorted()
    };
    const injected = Reflect.get(globalThis, "__APPCTL_BUILD_ID__");
    const buildId = this.identityInput.build?.id ?? (typeof injected === "string" ? injected : undefined) ?? "dev";
    return {
      ...document,
      build: {
        displayVersion,
        machineVersion: this.identityInput.build?.machineVersion ?? `${buildId}-${describeHash(document)}`
      }
    };
  }
  async operation({
    kind,
    params
  }) {
    const { name, input } = decode(OpParams, params);
    const op = this.operations.get(name);
    if (op === undefined || op.kind !== kind)
      throw new ControlError("UnknownOp", `${kind}: ${name}`, -32601);
    const value = await op.run(input === undefined ? {} : input);
    if (kind === "command")
      this.changed();
    return value;
  }
  wait(params) {
    const options = decode(WaitParams, params);
    const timeoutMs = options.timeoutMs ?? 5000;
    if (Number.isFinite(timeoutMs) === false || timeoutMs < 0 || timeoutMs > 300000)
      throw new ControlError("InvalidInput", "timeoutMs must be between 0 and 300000", -32602);
    const { promise, resolve, reject } = Promise.withResolvers();
    let settled = false, running = false, dirty = false;
    const finish = ({ error, value } = {}) => {
      if (settled === true)
        return;
      settled = true;
      clearTimeout(deadline);
      clearInterval(poll);
      unsubscribe();
      if (Boolean(error) === true)
        reject(error);
      else
        resolve(value);
    };
    const check = async () => {
      if (settled === true)
        return;
      if (running === true) {
        dirty = true;
        return;
      }
      running = true;
      try {
        const value = await this.operation({
          kind: "query",
          params: { name: options.query, input: options.input }
        });
        if (matches(Reflect.get(value, "value"), options.predicate) === true)
          finish({ value });
      } catch (error) {
        finish({ error });
      } finally {
        running = false;
        if (dirty === true) {
          dirty = false;
          check();
        }
      }
    };
    const unsubscribe = this.subscribe(() => {
      check();
    });
    const deadline = setTimeout(() => finish({ error: new ControlError("Timeout", `Condition did not match in ${timeoutMs}ms`) }), timeoutMs);
    const poll = this.pushSources > 0 ? undefined : setInterval(() => {
      check();
    }, 100);
    check();
    return promise;
  }
  async call(method, params = {}) {
    try {
      let value;
      switch (method) {
        case "app.describe":
          value = this.describe();
          break;
        case "app.query":
          value = await this.operation({ kind: "query", params });
          break;
        case "app.invoke":
          value = await this.operation({ kind: "command", params });
          break;
        case "app.wait":
          value = await this.wait(params);
          break;
        case "app.screenshot": {
          const handler = this.capabilities.get("screenshot");
          if (handler === undefined)
            throw new ControlError("CapabilityUnavailable", "No screenshot capability installed");
          value = decode(Screenshot, await handler(decode(ScreenshotParams, params)));
          break;
        }
        case "app.logs": {
          const { since } = decode(Schema.Struct({ since: Schema.optional(Schema.Finite) }), params);
          value = this.logRing.filter((entry) => entry.sequence > (since ?? 0));
          break;
        }
        default:
          throw new ControlError("MethodNotFound", method, -32601);
      }
      this.record(method, undefined, params);
      return value;
    } catch (error) {
      this.record(method, error instanceof ControlError ? error.tag : "InternalError", params);
      throw error;
    }
  }
  record(method, tag, params) {
    const name = params !== null && typeof params === "object" && "name" in params && typeof params.name === "string" ? params.name : undefined;
    this.logRing.push({
      sequence: ++this.sequence,
      time: new Date().toISOString(),
      method,
      ...name !== undefined && name !== "" ? { name } : {},
      ...tag !== undefined && tag !== "" ? { tag } : {}
    });
    if (this.logRing.length > 200)
      this.logRing.shift();
  }
  async handle(raw) {
    let request;
    try {
      request = typeof raw === "string" ? parseRequest(raw) : parseRequest(JSON.stringify(raw));
      return {
        jsonrpc: "2.0",
        id: request.id,
        result: await this.call(request.method, request.params)
      };
    } catch (error) {
      return failure(request?.id ?? null, error);
    }
  }
}
var AppControl = { make: (identity) => new Control(identity) };
export {
  AppControl,
  Control,
  canonical,
  describeHash
};
