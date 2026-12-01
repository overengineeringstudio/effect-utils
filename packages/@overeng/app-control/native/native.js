// Generated file - DO NOT EDIT
// Source: native.js.genie.ts
// Generated from packages/@overeng/app-control/src/native.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:acf2fc3628bb6ada8b18eeb0c97996e9bfc1c0ef12fed3be8dc83a528b9f289e
// packages/@overeng/app-control/src/native.ts
import { readFile } from "node:fs/promises";
import { UiAttach, decodeOwnerConfig } from "./config.js";
import { Discovery, decode } from "./protocol.js";
import { broker } from "./transports/broker-client.js";
var ownerConfig = async (app, options = {}) => {
  const env = options.env ?? process.env;
  const state = env.APPCTL_STATE ?? (env.XDG_RUNTIME_DIR ?? "/tmp") + "/appctl/broker.json";
  const discovery = decode(Discovery, JSON.parse(await readFile(state, "utf8")));
  const uiAttach = options.uiAttach ?? (env.APPCTL_UI_ATTACH !== undefined && env.APPCTL_UI_ATTACH !== "" ? decode(UiAttach, JSON.parse(env.APPCTL_UI_ATTACH)) : undefined);
  return decodeOwnerConfig({
    ...discovery,
    instanceId: env.APPCTL_INSTANCE ?? app + "-" + process.pid,
    platform: options.platform ?? process.platform,
    ...uiAttach !== undefined ? { uiAttach } : {}
  });
};
var enable = async (app, options = {}) => {
  if ((options.development ?? true) === false)
    return;
  const config = await ownerConfig(app.control.identity.app, options);
  const transport = await app.control.expose(broker(config));
  let disposed = false;
  return {
    async dispose() {
      if (disposed === true)
        return;
      disposed = true;
      await transport.dispose();
      app.dispose();
    }
  };
};
export {
  enable,
  ownerConfig
};
