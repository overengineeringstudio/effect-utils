import type { IncomingMessage, ServerResponse } from 'node:http'

import type { OwnerConfig } from './config.ts'
import { ownerConfig } from './native.ts'
interface DevServer {
  middlewares: {
    use(
      path: string,
      handler: (request: IncomingMessage, response: ServerResponse) => void,
    ): unknown
  }
}
/** Vite's structural plugin contract; no runtime Vite dependency enters the core package. */
export const appctl = (options: { uiAttach?: OwnerConfig['uiAttach']; buildId?: string } = {}) => ({
  name: 'appctl-owner-config',
  apply: 'serve' as const,
  transformIndexHtml: () => [
    {
      tag: 'script',
      children:
        'globalThis.__APPCTL_DEV__=true;globalThis.__APPCTL_BUILD_ID__=' +
        JSON.stringify(options.buildId ?? process.env.APPCTL_BUILD_ID ?? 'dev').replaceAll(
          '<',
          '\\u003c',
        ) +
        ';',
      injectTo: 'head-prepend' as const,
    },
  ],
  configureServer(server: DevServer) {
    server.middlewares.use('/@appctl/owner.json', (request, response) => {
      const app = new URL(request.url ?? '/', 'http://localhost').searchParams.get('app')
      response.setHeader('cache-control', 'no-store')
      response.setHeader('content-type', 'application/json')
      if (app === null || app === '') {
        response.statusCode = 400
        response.end(JSON.stringify({ error: 'app required' }))
        return
      }
      void ownerConfig(app, { uiAttach: options.uiAttach, platform: 'web' }).then(
        (config) => response.end(JSON.stringify(config)),
        (error) => {
          response.statusCode = 503
          response.end(JSON.stringify({ error: String(error) }))
        },
      )
    })
  },
})
