// Generated file - DO NOT EDIT
// Source: client.js.genie.ts
// Generated from packages/@overeng/app-control/src/client.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:a5de2370ec1957887aaba587d3c27ac3843811c46c03d02c0824ca5a5e85b96a
// packages/@overeng/app-control/src/client.ts
import { readFile } from "node:fs/promises";
import { Schema } from "effect";
import {
  Build,
  ControlError,
  Discovery,
  OpParams,
  Screenshot,
  WaitParams,
  RpcResponse,
  decode,
  result,
  validateDocument
} from "./protocol.js";
var JsonObject = Schema.Record(Schema.String, Schema.Unknown);
var Description = Schema.Struct({
  app: Schema.String,
  build: Build,
  protocolVersion: Schema.Literal(3),
  ops: Schema.Array(Schema.Struct({
    name: Schema.String,
    kind: Schema.Literals(["query", "command"]),
    description: Schema.String,
    effect: Schema.Literals(["read", "write", "destructive"]),
    input: JsonObject,
    output: JsonObject,
    examples: Schema.Array(Schema.Unknown)
  })),
  capabilities: Schema.Array(Schema.String)
});
var brokerConnection = async (options = {}) => {
  const discovery = options.port !== undefined && options.token !== undefined && options.token !== "" ? decode(Discovery, options) : decode(Discovery, JSON.parse(await readFile(options.stateFile ?? `${process.env.XDG_RUNTIME_DIR ?? "/tmp"}/appctl/broker.json`, "utf8")));
  const url = new URL(`http://127.0.0.1:${discovery.port}/rpc`);
  if (options.app !== undefined && options.app !== "")
    url.searchParams.set("app", options.app);
  if (options.instance !== undefined && options.instance !== "")
    url.searchParams.set("instance", options.instance);
  const lifecycle = new AbortController;
  return {
    async request(request) {
      const response = await fetch(url, {
        method: "POST",
        headers: { authorization: `Bearer ${discovery.token}`, "content-type": "application/json" },
        body: JSON.stringify(request),
        signal: AbortSignal.any([lifecycle.signal, AbortSignal.timeout(302000)])
      });
      const value = await response.json();
      return decode(RpcResponse, value);
    },
    dispose() {
      lifecycle.abort();
    }
  };
};
var createClient = (connection) => {
  let sequence = 0;
  let description;
  const send = async ({
    method,
    params = {}
  }) => {
    const id = ++sequence;
    const response = await connection.request({ jsonrpc: "2.0", id, method, params });
    if (response.id !== id)
      throw new ControlError("ResponseMismatch", "Response ID did not match request");
    return result(response);
  };
  const describe = async () => {
    description = decode(Description, await send({ method: "app.describe" }));
    return description;
  };
  return {
    describe,
    async call(method, params = {}) {
      if (method === "app.describe")
        return describe();
      if (method === "app.query" || method === "app.invoke" || method === "app.wait") {
        const info = description ?? await describe();
        const waiting = method === "app.wait";
        const parsed = waiting === true ? decode(WaitParams, params) : decode(OpParams, params);
        const name = "query" in parsed ? parsed.query : parsed.name;
        const op = info.ops.find((candidate) => candidate.name === name && candidate.kind === (method === "app.invoke" ? "command" : "query"));
        if (op === undefined)
          throw new ControlError("UnknownOp", name, -32601);
        validateDocument(op.input, parsed.input === undefined ? {} : parsed.input);
        return validateDocument(op.output, await send({ method, params }));
      }
      if (method === "app.screenshot")
        return decode(Screenshot, await send({ method, params }));
      return send({ method, params });
    },
    dispose: () => connection.dispose()
  };
};
export {
  Description,
  brokerConnection,
  createClient
};
