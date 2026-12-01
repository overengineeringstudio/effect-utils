// Generated file - DO NOT EDIT
// Source: config.js.genie.ts
// Generated from packages/@overeng/app-control/src/config.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:d8ff10bbfee673d589b3d2f7eed9be25a6a2d8ded8775976bfe844c86f562bfd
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
