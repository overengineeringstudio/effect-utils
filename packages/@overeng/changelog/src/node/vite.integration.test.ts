import { NodeServices } from '@effect/platform-node'
import { describe, expect, it } from '@effect/vitest'
import { Effect, Schema } from 'effect'
import * as FileSystem from 'effect/FileSystem'
import { FetchHttpClient, HttpClient } from 'effect/http'
import * as Path from 'effect/Path'
import { createServer } from 'vite'

import { encodeScreenshotRecord, type ChangelogProjection } from '../compiler.ts'
import {
  CHANGELOG_MANIFEST_FILENAME,
  makeChangelogContract,
  NonEmptyTrimmedString,
} from '../contract.ts'
import type { ChangelogConfig } from './config.ts'
import { buildChangelog } from './load.ts'
import { changelogVitePlugin } from './vite.ts'

const contract = makeChangelogContract({
  product: 'vite-test',
  text: NonEmptyTrimmedString,
  fields: {},
})
const publicOnly: ChangelogProjection<string, object> = {
  include: (entry) => entry.title === 'Public',
}

const product = Effect.fn(function* () {
  const fs = yield* FileSystem.FileSystem
  const path = yield* Path.Path
  const root = yield* fs.makeTempDirectoryScoped({ prefix: 'changelog-vite-' })
  const files = {
    '.changelog/2026-11-20-public.ts': `export const entry = { title: 'Public', summary: 'Visible.' }\n`,
    '.changelog/2026-11-22-private.ts': `export const entry = {
      title: 'Private', summary: 'Secret.',
      screenshot: { alt: 'Private image', crop: { target: '#private' }, annotations: [] },
    }\n`,
    '.changelog/2026-11-22-private.scene.ts': 'export const scene = async () => {}\n',
    '.changelog/screenshots/2026-11-22-private.json': encodeScreenshotRecord({
      hash: 'sha256:test',
      images: [{ viewport: 'phone', scheme: 'light', file: 'private.png', width: 10, height: 10 }],
    }),
    '.changelog/screenshots/private.png': new Uint8Array([137, 80, 78, 71]),
  }
  for (const [file, content] of Object.entries(files)) {
    const target = path.join(root, file)
    yield* fs.makeDirectory(path.dirname(target), { recursive: true })
    yield* typeof content === 'string'
      ? fs.writeFileString(target, content)
      : fs.writeFile(target, content)
  }
  const theme = {
    ink: '#000',
    badgeFill: '#ff0',
    badgeInk: '#000',
    captionInk: '#000',
    captionHalo: '#fff',
    highlight: '#ff0',
    fontFamily: 'sans-serif',
  }
  const config: ChangelogConfig<string, object> = {
    root,
    contract,
    sourcePaths: [],
    projections: { public: publicOnly },
    screenshots: {
      viewports: [],
      schemes: [],
      themes: { light: theme, dark: theme },
      inputs: [],
      renderText: (text) => text,
    },
  }
  return config
})

const serve = Effect.fn(function* ({
  config,
  projection,
}: {
  readonly config: ChangelogConfig<string, object>
  readonly projection?: ChangelogProjection<string, object>
}) {
  const server = yield* Effect.acquireRelease(
    Effect.promise(() =>
      createServer({
        configFile: false,
        root: config.root,
        logLevel: 'silent',
        server: { host: '127.0.0.1', port: 0 },
        plugins: [
          {
            name: 'test-build-identity',
            configureServer(vite) {
              vite.middlewares.use('/build-identity.json', (_request, response) => {
                response.setHeader('content-type', 'application/json')
                response.end('{"machineVersion":"dev-test"}')
              })
            },
          },
          changelogVitePlugin({ config, projection }),
        ],
      }),
    ),
    (vite) => Effect.promise(() => vite.close()),
  )
  yield* Effect.promise(() => server.listen())
  const origin = server.resolvedUrls?.local[0]
  if (origin === undefined)
    return yield* Effect.die(new Error('Vite did not publish its listening URL'))
  return origin
})

describe('changelog Vite dev middleware', () => {
  it.effect('does not serve excluded entries or their published screenshot assets', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const config = yield* product()
        const full = yield* buildChangelog({
          config,
          machineVersion: 'dev-test',
          projection: 'all',
        })
        const privateAsset = full.assets[0]
        if (privateAsset === undefined)
          return yield* Effect.die(new Error('Fixture has no private asset'))
        const origin = yield* serve({ config, projection: publicOnly })
        const response = yield* HttpClient.get(new URL(CHANGELOG_MANIFEST_FILENAME, origin).href)
        expect(response.status).toBe(200)
        const manifest = yield* Schema.decodeEffect(Schema.fromJsonString(contract.Manifest))(
          yield* response.text,
        )
        expect(manifest.entries.map((entry) => entry.id)).toEqual(['2026-11-20-public'])
        const excluded = yield* HttpClient.get(new URL(privateAsset.fileName, origin).href)
        expect(excluded.status).toBe(404)
      }),
    ).pipe(Effect.provide([NodeServices.layer, FetchHttpClient.layer])),
  )

  it.effect('fails when configured projections have no explicit selection', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const config = yield* product()
        const origin = yield* serve({ config })
        const response = yield* HttpClient.get(new URL(CHANGELOG_MANIFEST_FILENAME, origin).href)
        expect(response.status).toBe(500)
        expect(yield* response.text).toContain(
          'configured projections require an explicit projection',
        )
      }),
    ).pipe(Effect.provide([NodeServices.layer, FetchHttpClient.layer])),
  )
})
