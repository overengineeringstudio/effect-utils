import { NodeServices } from '@effect/platform-node'
import { it } from '@effect/vitest'
import { Deferred, Effect, Fiber, FileSystem, Option, Schema } from 'effect'
import { expect } from 'vitest'

import { utf8Bytes } from '@overeng/content-address'

import {
  DataGraph,
  GraphError,
  GraphExecutionError,
  GraphStore,
  NodeKind,
  type NodeDef,
} from './mod.ts'

const accepted = (value: string) => ({
  _tag: 'Accepted' as const,
  outputs: { value: { bytes: utf8Bytes(value), mediaType: 'text/plain' } },
  receipts: [],
})

const node = (
  name: string,
  execute: NodeDef['execute'],
  inputs: NodeDef['inputs'] = () => ({}),
): NodeDef => {
  const kind = Schema.decodeSync(NodeKind)(name)
  return {
    _tag: 'Derive',
    kind,
    outputs: ['value'],
    recipe: () => ({ kind, version: '1', config: {} }),
    inputs,
    execute,
  }
}

const ref = (definition: NodeDef) =>
  DataGraph.ref({ node: definition, scope: {}, output: 'value' })

const withStore = <TValue, TError>(effect: Effect.Effect<TValue, TError, GraphStore>) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const root = yield* fs.makeTempDirectoryScoped({ prefix: 'data-graph-parallel-' })
    return yield* effect.pipe(Effect.provide(GraphStore.fileSystem(root)))
  }).pipe(Effect.provide(NodeServices.layer), Effect.scoped)

for (const concurrency of [undefined, 2]) {
  it.effect(
    `overlaps independent sibling executors with concurrency ${concurrency ?? 'default'}`,
    () =>
      withStore(
        Effect.gen(function* () {
          const entered = yield* Deferred.make<void>()
          const release = yield* Deferred.make<void>()
          let active = 0
          let peak = 0
          const sibling = (name: string) =>
            node(name, () =>
              Effect.gen(function* () {
                active++
                peak = Math.max(peak, active)
                if (active === 2) yield* Deferred.succeed(entered, undefined)
                yield* Deferred.await(release)
                active--
                return accepted(name)
              }),
            )
          const left = sibling('parallel-left')
          const right = sibling('parallel-right')
          const target = node('parallel-root', () => Effect.succeed(accepted('root')), () => ({
            left: ref(left),
            right: ref(right),
          }))
          const pull = yield* DataGraph.materialize(
            ref(target),
            concurrency === undefined ? {} : { concurrency },
          ).pipe(Effect.forkChild)
          // Neither sibling can finish until both have entered their executor.
          yield* Deferred.await(entered)
          expect(peak).toBe(2)
          yield* Deferred.succeed(release, undefined)
          const result = yield* Fiber.join(pull)
          expect(result.trace).toHaveLength(3)
          expect(result.outcome._tag).toBe('Executed')
          expect(active).toBe(0)
        }),
      ),
    { timeout: 60_000 },
  )
}

it.effect(
  'executes a shared diamond dependency once during a parallel pull',
  () =>
    withStore(
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>()
        const release = yield* Deferred.make<void>()
        let sharedCalls = 0
        const shared = node('diamond-shared', () =>
          Effect.gen(function* () {
            sharedCalls++
            yield* Deferred.succeed(entered, undefined)
            yield* Deferred.await(release)
            return accepted('shared')
          }),
        )
        const branch = (name: string) =>
          node(name, () => Effect.succeed(accepted(name)), () => ({ shared: ref(shared) }))
        const left = branch('diamond-left')
        const right = branch('diamond-right')
        const target = node('diamond-root', () => Effect.succeed(accepted('root')), () => ({
          left: ref(left),
          right: ref(right),
        }))
        const pull = yield* DataGraph.materialize(ref(target), { concurrency: 8 }).pipe(Effect.forkChild)
        yield* Deferred.await(entered)
        yield* Deferred.succeed(release, undefined)
        const result = yield* Fiber.join(pull)
        expect(sharedCalls).toBe(1)
        expect(result.trace).toHaveLength(4)
        expect(result.trace.filter((entry) => entry.kind === shared.kind)).toHaveLength(1)
      }),
    ),
  { timeout: 60_000 },
)

it.effect(
  'executes a node once across concurrent pulls sharing a store',
  () =>
    withStore(
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>()
        const secondStarted = yield* Deferred.make<void>()
        const release = yield* Deferred.make<void>()
        let calls = 0
        const target = node('cross-pull-shared', () =>
          Effect.gen(function* () {
            calls++
            yield* Deferred.succeed(entered, undefined)
            yield* Deferred.await(release)
            return accepted('shared')
          }),
        )
        const first = yield* DataGraph.materialize(ref(target)).pipe(Effect.forkChild)
        yield* Deferred.await(entered)
        const second = yield* Deferred.succeed(secondStarted, undefined).pipe(
          Effect.andThen(DataGraph.materialize(ref(target))),
          Effect.forkChild,
        )
        yield* Deferred.await(secondStarted)
        yield* Deferred.succeed(release, undefined)
        const results = yield* Effect.all([Fiber.join(first), Fiber.join(second)])
        expect(calls).toBe(1)
        expect(results.map((result) => result.outcome._tag).toSorted()).toEqual(['Executed', 'Reused'])
        expect(results[0].materialization.digest).toBe(results[1].materialization.digest)
      }),
    ),
  { timeout: 60_000 },
)

it.effect(
  'releases execution and writer locks after an executor fails',
  () =>
    withStore(
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>()
        const secondStarted = yield* Deferred.make<void>()
        const release = yield* Deferred.make<void>()
        let calls = 0
        const failure = new GraphExecutionError({ message: 'expected executor failure' })
        const target = node('failure-recovery', () =>
          Effect.gen(function* () {
            calls++
            if (calls === 1) {
              yield* Deferred.succeed(entered, undefined)
              yield* Deferred.await(release)
              return yield* Effect.fail(failure)
            }
            return accepted('recovered')
          }),
        )
        const first = yield* DataGraph.materialize(ref(target)).pipe(Effect.flip, Effect.forkChild)
        yield* Deferred.await(entered)
        const second = yield* Deferred.succeed(secondStarted, undefined).pipe(
          Effect.andThen(DataGraph.materialize(ref(target))),
          Effect.forkChild,
        )
        yield* Deferred.await(secondStarted)
        yield* Deferred.succeed(release, undefined)
        expect(yield* Fiber.join(first)).toEqual(failure)
        expect((yield* Fiber.join(second)).outcome._tag).toBe('Executed')
        expect((yield* DataGraph.materialize(ref(target))).outcome._tag).toBe('Reused')
        expect(calls).toBe(2)
      }),
    ),
  { timeout: 60_000 },
)

it.effect(
  'fails a dependency cycle instead of waiting on its own in-flight execution',
  () =>
    withStore(
      Effect.gen(function* () {
        let calls = 0
        const execute = () =>
          Effect.sync(() => {
            calls++
            return accepted('unreachable')
          })
        const left: NodeDef = node('cycle-left', execute, () => ({ right: ref(right) }))
        const right = node('cycle-right', execute, () => ({ left: ref(left) }))
        const error = yield* DataGraph.materialize(ref(left), { concurrency: 8 }).pipe(Effect.flip)
        expect(error).toBeInstanceOf(GraphError)
        expect(calls).toBe(0)
      }),
    ),
  { timeout: 60_000 },
)

it.effect(
  'rejects a commit when an upstream selection changes during execution',
  () =>
    withStore(
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>()
        const release = yield* Deferred.make<void>()
        let observation = 0
        const upstream: NodeDef = {
          ...node('stale-upstream', () => Effect.sync(() => accepted(String(++observation)))),
          _tag: 'Observe',
        }
        const target = node(
          'stale-dependent',
          () =>
            Effect.gen(function* () {
              yield* Deferred.succeed(entered, undefined)
              yield* Deferred.await(release)
              return accepted('stale result')
            }),
          () => ({ upstream: ref(upstream) }),
        )
        yield* DataGraph.materialize(ref(upstream), {
          refresh: [DataGraph.nodeId({ kind: upstream.kind, scope: {} })],
        })
        const pull = yield* DataGraph.materialize(ref(target)).pipe(Effect.flip, Effect.forkChild)
        yield* Deferred.await(entered)
        yield* DataGraph.materialize(ref(upstream), {
          refresh: [DataGraph.nodeId({ kind: upstream.kind, scope: {} })],
        })
        yield* Deferred.succeed(release, undefined)
        expect(yield* Fiber.join(pull)).toBeInstanceOf(GraphError)
        expect(observation).toBe(2)
        expect(Option.isNone(yield* DataGraph.getHead({ kind: target.kind, scope: {} }))).toBe(true)
      }),
    ),
  { timeout: 60_000 },
)
