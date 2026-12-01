// Generated file - DO NOT EDIT
// Source: enable.js.genie.ts
// Generated from packages/@overeng/app-control/src/enable.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:b407643ca36a7ea65fc3abd06b9c58161516466bbf12a14cc8c1ea571f28b13f
// packages/@overeng/app-control/src/enable.ts
import { decodeOwnerConfig } from "./config.js";
import { broker } from "./transports/broker-client.js";
import { broker as broker2 } from "./transports/broker-client.js";
import { poll } from "./poll.js";
var enable = async (app, options = {}) => {
  const resources = options.resources ?? [];
  let disposed = false;
  let transport;
  const page = typeof window === "undefined" ? undefined : window;
  const stop = () => {
    cleanup();
  };
  const cleanup = async () => {
    if (disposed === true)
      return;
    disposed = true;
    const errors = [];
    try {
      page?.removeEventListener("pagehide", stop);
    } catch (error) {
      errors.push(error);
    }
    for (const resource of [...transport === undefined ? [] : [transport], ...resources, app]) {
      try {
        await resource.dispose();
      } catch (error) {
        errors.push(error);
      }
    }
    if (errors.length > 0)
      throw new AggregateError(errors, "appctl cleanup failed");
  };
  if (options.connection === undefined && Reflect.get(globalThis, "__APPCTL_DEV__") !== true)
    return { dispose: cleanup };
  try {
    let connection = options.connection;
    if (connection === undefined) {
      const url = new URL("/@appctl/owner.json", location.href);
      url.searchParams.set("app", app.control.identity.app);
      const response = await fetch(url, { cache: "no-store", credentials: "same-origin" });
      if (response.ok === false)
        throw new Error("appctl owner config failed: " + response.status);
      const config = decodeOwnerConfig(await response.json());
      const owner = page ?? globalThis;
      const key = Symbol.for("@overeng/app-control/page-id");
      let pageId = Reflect.get(owner, key);
      if (typeof pageId !== "string") {
        pageId = crypto.randomUUID();
        Reflect.set(owner, key, pageId);
      }
      connection = { ...config, instanceId: `${config.instanceId}-${pageId}` };
    }
    transport = await app.control.expose(broker(connection));
    page?.addEventListener("pagehide", stop, { once: true });
    return { dispose: cleanup };
  } catch (error) {
    let failures;
    try {
      await cleanup();
    } catch (cleanupError) {
      failures = [error, cleanupError];
    }
    if (failures !== undefined)
      throw new AggregateError(failures, "appctl enable and cleanup failed", { cause: error });
    throw error;
  }
};
export {
  broker2 as broker,
  enable,
  poll
};
