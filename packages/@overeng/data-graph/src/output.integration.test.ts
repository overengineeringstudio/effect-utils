import { createHash } from 'node:crypto'
import { join } from 'node:path'
import { NodeServices } from '@effect/platform-node'
import { it } from '@effect/vitest'
import { Effect, FileSystem, Schema } from 'effect'
import { expect } from 'vitest'

import { ContentDescriptorMismatchError, objectPathForDigest } from '@overeng/content-address'
import { DataGraph, GraphStore, NodeKind, type NodeDef } from './mod.ts'

it.effect('streams and admits a >100 MiB file without buffered graph reads, including warm verification', () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const root = yield* fs.makeTempDirectoryScoped({ prefix: 'data-graph-large-output-' })
    yield* Effect.gen(function* () {
      const base = yield* GraphStore
      const hash = createHash('sha256')
      const chunkSize = 64 * 1024
      const chunkCount = 1617
      let calls = 0
      const streamKind = yield* Schema.decodeEffect(NodeKind)('large-stream')
      const source: NodeDef = {
        _tag: 'Derive', kind: streamKind, outputs: ['audio'], inputs: () => ({}),
        recipe: () => ({ kind: streamKind, version: '1', config: {} }),
        execute: () => Effect.sync(() => {
          calls++
          return {
            _tag: 'Accepted' as const, receipts: [], outputs: { audio: {
              mediaType: 'audio/wav',
              stream: (async function* () {
                const chunk = new Uint8Array(chunkSize)
                for (let index = 0; index < chunkCount; index++) {
                  chunk.fill(index % 251)
                  hash.update(chunk)
                  yield chunk
                }
              })(),
            } },
          }
        }),
      }
      yield* Effect.gen(function* () {
        const target = DataGraph.ref({ node: source, scope: {}, output: 'audio' })
        const first = yield* DataGraph.materialize(target)
        expect(first.output.byteLength).toBeGreaterThan(100 * 1024 * 1024)
        expect(first.output.digest).toBe(`sha256:${hash.digest('hex')}`)
        const path = join(root, objectPathForDigest(first.output.digest))
        const fileKind = yield* Schema.decodeEffect(NodeKind)('large-file')
        const file: NodeDef = {
          _tag: 'Derive', kind: fileKind, outputs: ['audio'], inputs: () => ({ source: target }),
          recipe: () => ({ kind: fileKind, version: '1', config: {} }),
          execute: () => Effect.succeed({
            _tag: 'Accepted', receipts: [],
            outputs: { audio: { path, mediaType: 'audio/wav', expected: first.output } },
          }),
        }
        const fileTarget = DataGraph.ref({ node: file, scope: {}, output: 'audio' })
        expect((yield* DataGraph.materialize(fileTarget)).output).toEqual(first.output)
        expect((yield* DataGraph.materialize(fileTarget)).outcome._tag).toBe('Reused')
        expect(calls).toBe(1)
        yield* fs.truncate(path, 1)
        expect(yield* DataGraph.materialize(fileTarget).pipe(Effect.flip)).toBeInstanceOf(ContentDescriptorMismatchError)
      }).pipe(Effect.provideService(GraphStore, {
        ...base,
        get: (descriptor) => descriptor.byteLength > 1024 * 1024
          ? Effect.die('Large output was buffered through GraphStore.get')
          : base.get(descriptor),
      }))
    }).pipe(Effect.provide(GraphStore.fileSystem(root)))
  }).pipe(Effect.provide(NodeServices.layer), Effect.scoped),
  { timeout: 60_000 },
)
