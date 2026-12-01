import { NodeRuntime, NodeServices } from '@effect/platform-node'
import { Effect, FileSystem, Schema } from 'effect'

import { utf8Bytes } from '@overeng/content-address'

import { DataGraph, GraphStore, NodeKind, type NodeDef, type NodeRef } from './mod.ts'

const nodeCount = 8
const delayMs = 25

/** Each measurement gets a cold filesystem store, so reuse cannot hide executor work. */
const measure = (concurrency: number) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const root = yield* fs.makeTempDirectoryScoped({ prefix: 'data-graph-parallel-bench-' })
    let active = 0
    let peakExecutorConcurrency = 0
    const inputs: Record<string, NodeRef> = {}
    for (let index = 0; index < nodeCount; index++) {
      const kind = yield* Schema.decodeEffect(NodeKind)(`parallel-bench-${index}`)
      const node: NodeDef = {
        _tag: 'Derive',
        kind,
        outputs: ['value'],
        inputs: () => ({}),
        recipe: () => ({ kind, version: '1', config: {} }),
        execute: () =>
          Effect.gen(function* () {
            active++
            peakExecutorConcurrency = Math.max(peakExecutorConcurrency, active)
            yield* Effect.sleep(`${delayMs} millis`)
            return {
              _tag: 'Accepted' as const,
              outputs: { value: { bytes: utf8Bytes(String(index)), mediaType: 'text/plain' } },
              receipts: [],
            }
          }).pipe(Effect.ensuring(Effect.sync(() => { active-- }))),
      }
      inputs[`input-${index}`] = DataGraph.ref({ node, scope: {}, output: 'value' })
    }
    const kind = yield* Schema.decodeEffect(NodeKind)('parallel-bench-root')
    const target: NodeDef = {
      _tag: 'Derive',
      kind,
      outputs: ['value'],
      inputs: () => inputs,
      recipe: () => ({ kind, version: '1', config: {} }),
      execute: () => Effect.succeed({
        _tag: 'Accepted' as const,
        outputs: { value: { bytes: utf8Bytes('complete'), mediaType: 'text/plain' } },
        receipts: [],
      }),
    }
    const elapsedMs = yield* Effect.gen(function* () {
      const started = performance.now()
      yield* DataGraph.materialize(
        DataGraph.ref({ node: target, scope: {}, output: 'value' }),
        { concurrency },
      )
      return performance.now() - started
    }).pipe(Effect.provide(GraphStore.fileSystem(root)))
    return { nodeCount, delayMs, concurrency, elapsedMs, peakExecutorConcurrency }
  }).pipe(Effect.scoped)

Effect.gen(function* () {
  for (const concurrency of [1, 8]) {
    const result = yield* measure(concurrency)
    console.log(JSON.stringify(result))
  }
}).pipe(Effect.provide(NodeServices.layer), NodeRuntime.runMain)
