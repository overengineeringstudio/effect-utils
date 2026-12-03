// Generated file - DO NOT EDIT
// Source: native.js.genie.ts
// Generated from packages/@overeng/app-control/src/native.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:2c2be1c524b44471fa39a640aee4ae2f2469fd369372f63878754242db3754b5
// packages/@overeng/app-control/src/native.ts
import { lstat, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { UiAttach, decodeOwnerConfig } from "./config.js";
import { ControlError, Discovery, decode } from "./protocol.js";
import { broker } from "./transports/broker-client.js";
var currentUid = () => {
  const uid = process.getuid?.();
  if (uid === undefined)
    throw new ControlError("BrokerUnavailable", "Private broker discovery requires a user UID");
  return uid;
};
var statePath = (env = process.env) => join(env.XDG_RUNTIME_DIR ?? tmpdir(), env.XDG_RUNTIME_DIR === undefined ? `appctl-${currentUid()}` : "appctl", "broker.json");
var validateStateDirectory = async (path) => {
  const directory = await lstat(dirname(path));
  if (directory.isDirectory() === false || directory.uid !== currentUid() || (directory.mode & 511) !== 448)
    throw new ControlError("BrokerUnavailable", "Broker discovery directory must be owned by the current user with mode 0700");
};
var readDiscovery = async ({
  stateFile,
  env = process.env
} = {}) => {
  const state = stateFile ?? statePath(env);
  if (stateFile === undefined) {
    await validateStateDirectory(state);
    const file = await lstat(state);
    if (file.isFile() === false || file.uid !== currentUid() || (file.mode & 63) !== 0)
      throw new ControlError("BrokerUnavailable", "Broker discovery file must be private and owned by the current user");
  }
  return decode(Discovery, JSON.parse(await readFile(state, "utf8")));
};
var ownerConfig = async (app, options = {}) => {
  const env = options.env ?? process.env;
  const discovery = await readDiscovery({ stateFile: env.APPCTL_STATE, env });
  const uiAttach = options.uiAttach ?? (env.APPCTL_UI_ATTACH !== undefined && env.APPCTL_UI_ATTACH !== "" ? decode(UiAttach, JSON.parse(env.APPCTL_UI_ATTACH)) : undefined);
  return decodeOwnerConfig({
    ...discovery,
    instanceId: env.APPCTL_INSTANCE ?? app + "-" + process.pid,
    platform: options.platform ?? process.platform,
    ...uiAttach !== undefined ? { uiAttach } : {}
  });
};
var enable = async (app, options = {}) => {
  if ((options.development ?? process.env.NODE_ENV === "development") === false)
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
  ownerConfig,
  readDiscovery,
  statePath,
  validateStateDirectory
};
