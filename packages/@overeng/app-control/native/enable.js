// Generated file - DO NOT EDIT
// Source: enable.js.genie.ts
// Generated from packages/@overeng/app-control/src/enable.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:9d6632d5de32a5226c07142805c5aa83ebc76304dc04c40ce581ece237dbc7a0
// packages/@overeng/app-control/src/enable.ts
import { decodeOwnerConfig } from "./config.js";
import { broker } from "./transports/broker-client.js";
import { broker as broker2 } from "./transports/broker-client.js";
import { poll } from "./poll.js";
var enable = async (app, options = {}) => {
  const resources = options.resources ?? [];
  let disposed = false;
  const cleanup = async () => {
    if (disposed === true)
      return;
    disposed = true;
    for (const resource of resources) {
      await resource.dispose();
    }
    app.dispose();
  };
  if (options.connection === undefined && Reflect.get(globalThis, "__APPCTL_DEV__") !== true)
    return { dispose: cleanup };
  const connect = async () => {
    if (options.connection !== undefined)
      return options.connection;
    const url = new URL("/@appctl/owner.json", location.href);
    url.searchParams.set("app", app.control.identity.app);
    const response = await fetch(url, { cache: "no-store", credentials: "same-origin" });
    if (response.ok === false)
      throw new Error("appctl owner config failed: " + response.status);
    return decodeOwnerConfig(await response.json());
  };
  const transport = await app.control.expose(broker(await connect()));
  const resource = {
    async dispose() {
      if (disposed === true)
        return;
      if (typeof window !== "undefined")
        window.removeEventListener("pagehide", stop);
      await transport.dispose();
      await cleanup();
    }
  };
  const stop = () => {
    resource.dispose();
  };
  if (typeof window !== "undefined")
    window.addEventListener("pagehide", stop, { once: true });
  return resource;
};
export {
  broker2 as broker,
  enable,
  poll
};
