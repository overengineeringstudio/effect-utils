// Generated file - DO NOT EDIT
// Source: vite.js.genie.ts
// Generated from packages/@overeng/app-control/src/vite.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:b1f48d5f1fdafc5e305059a526467ace49d1785873c6bef6ad92b4ce1074ec6c
// packages/@overeng/app-control/src/vite.ts
import { ownerConfig } from "./native.js";
var appctl = (options = {}) => ({
  name: "appctl-owner-config",
  apply: "serve",
  transformIndexHtml: () => [
    {
      tag: "script",
      children: "globalThis.__APPCTL_DEV__=true;globalThis.__APPCTL_BUILD_ID__=" + JSON.stringify(options.buildId ?? process.env.APPCTL_BUILD_ID ?? "dev").replaceAll("<", "\\u003c") + ";",
      injectTo: "head-prepend"
    }
  ],
  configureServer(server) {
    server.middlewares.use("/@appctl/owner.json", (request, response) => {
      const app = new URL(request.url ?? "/", "http://localhost").searchParams.get("app");
      response.setHeader("cache-control", "no-store");
      response.setHeader("content-type", "application/json");
      if (app === null || app === "") {
        response.statusCode = 400;
        response.end(JSON.stringify({ error: "app required" }));
        return;
      }
      ownerConfig(app, { uiAttach: options.uiAttach, platform: "web" }).then((config) => response.end(JSON.stringify(config)), (error) => {
        response.statusCode = 503;
        response.end(JSON.stringify({ error: String(error) }));
      });
    });
  }
});
export {
  appctl
};
