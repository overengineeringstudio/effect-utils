// Generated file - DO NOT EDIT
// Source: config.js.genie.ts
// Generated from packages/@overeng/app-control/src/config.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:f1c47a1d5567cafce273531ebd4844ee1389ce3db8520f3284e915f2a04cd1d4
// packages/@overeng/app-control/src/config.ts
import { Schema } from "effect";
import { decode } from "./protocol.js";
var UiAttach = Schema.Struct({ endpoint: Schema.String, targetId: Schema.String });
var OwnerConfig = Schema.Struct({
  port: Schema.Finite,
  token: Schema.String,
  instanceId: Schema.String,
  platform: Schema.String,
  uiAttach: Schema.optional(UiAttach)
});
var decodeOwnerConfig = (value) => decode(OwnerConfig, value);
export {
  OwnerConfig,
  UiAttach,
  decodeOwnerConfig
};
