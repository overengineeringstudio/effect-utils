import { randomUUID } from 'node:crypto'
import { resolve } from 'node:path'

import { Clock, Context, Effect, Layer, Option, Schema, Semaphore } from 'effect'

import {
  ContentDescriptor,
  ContentManifest,
  canonicalJsonBytes,
  canonicalJsonString,
  descriptorForCanonicalJson,
  getBytes,
  getPinnedManifestDescriptor,
  makeFileSystemContentStore,
  pinManifest,
  putBytes,
  putFile,
  putStream,
  verifyStored,
  putManifest,
  type ContentAddressError,
  type ContentDigest,
  type ContentManifestEntry,
} from '@overeng/content-address'

/** Consumers own the meaning and canonicalization of scope and output bytes. */
export const NodeKind = Schema.NonEmptyString.pipe(
  Schema.check(Schema.isTrimmed()),
  Schema.brand('DataGraph.NodeKind'),
)
/** Validated, consumer-defined discriminator for a node definition. */
export type NodeKind = typeof NodeKind.Type
/** Logical identity includes scope and may select a particular output. */
export const NodeKey = Schema.Struct({
  kind: NodeKind,
  scope: Schema.Json,
  output: Schema.optional(Schema.NonEmptyString),
})
/** Decoded logical identity used by persisted heads and refresh requests. */
export type NodeKey = typeof NodeKey.Type
/** Version and configuration determine deterministic execution identity. */
export const Recipe = Schema.Struct({
  kind: NodeKind,
  version: Schema.NonEmptyString,
  config: Schema.Json,
})
/** Decoded recipe included in each action's content-addressed manifest. */
export type Recipe = typeof Recipe.Type

/** A graph invariant failed before a valid selection could be published. */
export class GraphError extends Schema.TaggedError<GraphError>()('GraphError', {
  nodeId: Schema.String,
  message: Schema.String,
}) {}
/** Executors report expected failures without publishing a new selection. */
export class GraphExecutionError extends Schema.TaggedError<GraphExecutionError>()(
  'GraphExecutionError',
  {
    message: Schema.String,
  },
) {}
/** Pulls expose graph, executor, storage and schema failures without erasing their causes. */
export type GraphFailure =
  | GraphError
  | GraphExecutionError
  | ContentAddressError
  | Schema.SchemaError

/** Store operations preserve the content-address package's descriptor and pin contracts. */
export interface GraphStoreApi {
  readonly withWriteLock: <TValue, TError, TEnvironment>(
    effect: Effect.Effect<TValue, TError, TEnvironment>,
  ) => Effect.Effect<TValue, TError, TEnvironment>
  readonly withNodeLock?: <TValue, TError, TEnvironment>(
    id: string,
    effect: Effect.Effect<TValue, TError, TEnvironment>,
  ) => Effect.Effect<TValue, TError, TEnvironment>
  readonly putFile?: (output: OutputFile) => Effect.Effect<ContentDescriptor, ContentAddressError>
  readonly putStream?: (output: OutputStream) => Effect.Effect<ContentDescriptor, ContentAddressError>
  readonly verify?: (descriptor: ContentDescriptor) => Effect.Effect<void, ContentAddressError>
  readonly put: (
    bytes: Uint8Array,
    mediaType: string,
    codec?: string,
    schemaVersion?: number,
  ) => Effect.Effect<ContentDescriptor, ContentAddressError>
  readonly get: (descriptor: ContentDescriptor) => Effect.Effect<Uint8Array, ContentAddressError>
  readonly manifest: (
    manifest: ContentManifest,
  ) => Effect.Effect<ContentDescriptor, ContentAddressError>
  readonly pin: (
    name: string,
    descriptor: ContentDescriptor,
  ) => Effect.Effect<void, ContentAddressError>
  readonly lookup: (
    name: string,
  ) => Effect.Effect<Option.Option<ContentDescriptor>, ContentAddressError>
}
// Separate layers for the same filesystem root share one process-local writer.
const writers = new Map<string, Semaphore.Semaphore>()
const nodeWriters = new Map<string, Map<string, { lock: Semaphore.Semaphore; users: number }>>()
const customNodeWriters = new WeakMap<GraphStoreApi, Map<string, { lock: Semaphore.Semaphore; users: number }>>()
const withNodeLock = <TValue, TError, TEnvironment>(
  locks: Map<string, { lock: Semaphore.Semaphore; users: number }>,
  id: string,
  effect: Effect.Effect<TValue, TError, TEnvironment>,
): Effect.Effect<TValue, TError, TEnvironment> =>
  Effect.suspend(() => {
    let entry = locks.get(id)
    if (entry === undefined) {
      entry = { lock: Semaphore.makeUnsafe(1), users: 0 }
      locks.set(id, entry)
    }
    const owned = entry
    owned.users++
    return owned.lock.withPermits(1)(effect).pipe(
      Effect.ensuring(Effect.sync(() => {
        owned.users--
        if (owned.users === 0) locks.delete(id)
      })),
    )
  })
/** Supplies CAS operations and serializes writers sharing a filesystem root. */
export class GraphStore extends Context.Service<GraphStore, GraphStoreApi>()(
  'DataGraph.GraphStore',
) {
  static fileSystem(root: string): Layer.Layer<GraphStore> {
    const store = makeFileSystemContentStore({ root })
    const identity = resolve(root)
    let writer = writers.get(identity)
    if (writer === undefined) {
      writer = Semaphore.makeUnsafe(1)
      writers.set(identity, writer)
    }
    const lock = writer
    let locks = nodeWriters.get(identity)
    if (locks === undefined) {
      locks = new Map()
      nodeWriters.set(identity, locks)
    }
    const nodes = locks
    return Layer.succeed(this, {
      withWriteLock: (effect) => lock.withPermits(1)(effect),
      withNodeLock: (id, effect) => withNodeLock(nodes, id, effect),
      putFile: (output) => putFile({ store, ...output }),
      putStream: (output) => putStream({ store, ...output }),
      verify: (descriptor) => verifyStored({ store, descriptor }),
      put: (bytes, mediaType, codec, schemaVersion) =>
        putBytes({
          store,
          bytes,
          mediaType,
          ...(codec === undefined ? {} : { codec }),
          ...(schemaVersion === undefined ? {} : { schemaVersion }),
        }),
      get: (descriptor) => getBytes({ store, descriptor }),
      manifest: (manifest) => putManifest({ store, manifest }),
      pin: (name, manifestDescriptor) => pinManifest({ store, name, manifestDescriptor }),
      lookup: (name) =>
        getPinnedManifestDescriptor({ store, name }).pipe(
          Effect.asSome,
          Effect.catchTag('ContentPinMissingError', () => Effect.succeedNone),
        ),
    })
  }
}

/** Executors return bytes with the metadata needed for content-addressed publication. */
export interface OutputBytes {
  readonly bytes: Uint8Array
  readonly mediaType: string
  readonly codec?: string
  readonly schemaVersion?: number
}
/** Files remain caller-owned and must stay readable until materialize completes. */
export interface OutputFile {
  readonly path: string
  readonly mediaType: string
  readonly codec?: string
  readonly schemaVersion?: number
  readonly expected?: ContentDescriptor
}
/** Streams are consumed once with bounded memory before selection can advance. */
export interface OutputStream {
  readonly stream: AsyncIterable<Uint8Array>
  readonly mediaType: string
  readonly codec?: string
  readonly schemaVersion?: number
  readonly expected?: ContentDescriptor
}
export type Output = OutputBytes | OutputFile | OutputStream
/** Rejections retain evidence but never replace the selected successful outputs. */
export type Execution =
  | {
      readonly _tag: 'Accepted'
      readonly outputs: Readonly<Record<string, Output>>
      readonly receipts: ReadonlyArray<ContentDescriptor>
    }
  | {
      readonly _tag: 'Rejected'
      readonly reason: string
      readonly receipts: ReadonlyArray<ContentDescriptor>
    }
/** Executors receive only scope and verified descriptors for declared inputs. */
export interface ExecutionContext {
  readonly scope: Schema.Json
  readonly inputs: Readonly<Record<string, ContentDescriptor>>
}
/** Executor services must be supplied by the consumer before constructing a definition. */
export interface NodeDef {
  readonly _tag: 'Derive' | 'Observe'
  readonly kind: NodeKind
  readonly outputs: ReadonlyArray<string>
  readonly recipe: (scope: Schema.Json) => Recipe
  readonly inputs: (scope: Schema.Json) => Readonly<Record<string, NodeRef>>
  readonly execute: (
    context: ExecutionContext,
  ) => Effect.Effect<
    Execution,
    GraphExecutionError | ContentAddressError | Schema.SchemaError,
    GraphStore
  >
}
/** Selects an output from one scoped node without changing the node's identity. */
export interface NodeRef {
  readonly node: NodeDef
  readonly scope: Schema.Json
  readonly output: string
}
/** Binds a definition, scope and declared output for a graph pull. */
export const ref = ({ node, scope, output }: NodeRef): NodeRef => ({ node, scope, output })
/** Stable node identity excludes the selected output dimension. */
export const nodeId = ({ kind, scope }: NodeKey): string =>
  canonicalJsonString({ schema: NodeKey, value: { kind, scope } })
/** Content-addressed node identity is stable across selected output names. */
export const nodeIdDigest = ({ kind, scope }: NodeKey): ContentDigest =>
  descriptorForCanonicalJson({ schema: NodeKey, value: { kind, scope }, schemaVersion: 1 }).digest
const hex = (digest: ContentDigest): string => digest.slice('sha256:'.length)
const headPin = (key: NodeKey): string => `data-graph/heads/${hex(nodeIdDigest(key))}`
const manifest = ({
  role,
  entries,
}: {
  readonly role: string
  readonly entries: ReadonlyArray<ContentManifestEntry>
}): ContentManifest => ContentManifest.make({ schemaVersion: 1, role, entries })
const actionManifest = ({
  recipe,
  inputs,
}: {
  readonly recipe: ContentDescriptor
  readonly inputs: Readonly<Record<string, ContentDescriptor>>
}): ContentManifest =>
  manifest({
    role: 'data-graph.action',
    entries: [
      { role: 'recipe', descriptor: recipe },
      ...Object.keys(inputs)
        .toSorted()
        .map((name) => ({
          role: 'input',
          logicalPath: name,
          descriptor: inputs[name]!,
        })),
    ],
  })

/** Pure action identity, using exactly the descriptors persisted during a pull. */
export const actionKey = ({
  recipe,
  inputs,
}: {
  readonly recipe: Recipe
  readonly inputs: Readonly<Record<string, ContentDescriptor>>
}): ContentDigest =>
  descriptorForCanonicalJson({
    schema: ContentManifest,
    value: actionManifest({
      recipe: descriptorForCanonicalJson({ schema: Recipe, value: recipe, schemaVersion: 1 }),
      inputs: inputs,
    }),
    schemaVersion: 1,
  }).digest
const decoder = new TextDecoder()
/** Internal immutable reads only; executor GraphStore.get remains uncached. */
class PullReads extends Context.Service<PullReads, Map<string, Uint8Array>>()(
  'DataGraph.PullReads',
) {}
const readVerified = Effect.fn('DataGraph.readVerified')(function* (descriptor: ContentDescriptor) {
  const store = yield* GraphStore
  const reads = yield* Effect.serviceOption(PullReads)
  const identity = canonicalJsonString({ schema: ContentDescriptor, value: descriptor })
  const cached = Option.isSome(reads) === true ? reads.value.get(identity) : undefined
  if (cached !== undefined) return cached
  const bytes = yield* store.get(descriptor)
  if (Option.isSome(reads) === true) reads.value.set(identity, bytes)
  return bytes
})
/** Large opaque objects are verified without retaining their bytes in the pull cache. */
const verifyObject = Effect.fn('DataGraph.verifyObject')(function* (descriptor: ContentDescriptor) {
  const store = yield* GraphStore
  if (store.verify !== undefined && descriptor.byteLength > 1024 * 1024)
    yield* store.verify(descriptor)
  else yield* readVerified(descriptor)
})
const readJson = Effect.fn('DataGraph.readJson')(function* <TSchema extends Schema.Codec<unknown>>(
  schema: TSchema,
  descriptor: ContentDescriptor,
) {
  return yield* Schema.decodeEffect(Schema.fromJsonString(schema))(
    decoder.decode(yield* readVerified(descriptor)),
  )
})
/** Persists canonical JSON with its schema before exposing its descriptor. */
export const writeJson = Effect.fn('DataGraph.writeJson')(function* <
  TSchema extends Schema.Codec<unknown>,
>(schema: TSchema, value: Schema.Schema.Type<TSchema>) {
  const store = yield* GraphStore
  return yield* store.put(
    canonicalJsonBytes({ schema, value }),
    'application/json',
    'canonical-json',
    1,
  )
})

/** Durable evidence of the latest accepted, rejected or failed invocation. */
export const AttemptStatus = Schema.Struct({
  _tag: Schema.Literals(['Accepted', 'Rejected', 'Failed']),
  action: ContentDescriptor,
  reason: Schema.optional(Schema.String),
  materialization: Schema.optional(ContentDescriptor),
  attempt: Schema.optional(ContentDescriptor),
})
/** Decoded attempt evidence remains independent of the selected successful head. */
export type AttemptStatus = typeof AttemptStatus.Type
const attemptPin = (key: NodeKey): string => `data-graph/attempts/${hex(nodeIdDigest(key))}`
const AttemptVerdict = Schema.Struct({
  _tag: Schema.Literals(['Accepted', 'Rejected']),
  action: ContentDescriptor,
})
const SelectionEvidence = Schema.TaggedStruct('SelectionEvidence', {
  latestAttempt: AttemptStatus,
  verdict: Schema.NullOr(AttemptVerdict),
})
// Bare attempt records remain readable for existing durable status pins.
const StoredSelectionEvidence = Schema.Union([SelectionEvidence, AttemptStatus])
const readSelectionEvidence = Effect.fn('DataGraph.readSelectionEvidence')(function* (
  key: NodeKey,
) {
  const store = yield* GraphStore
  const pinned = yield* store.lookup(attemptPin(key))
  if (Option.isNone(pinned) === true) return Option.none<typeof SelectionEvidence.Type>()
  const wrapper = yield* readJson(ContentManifest, pinned.value)
  const status = wrapper.entries.find((entry) => entry.role === 'status')
  if (wrapper.role !== 'data-graph.selection-status' || status === undefined)
    return yield* new GraphError({ nodeId: nodeId(key), message: 'Invalid selection status' })
  for (const entry of wrapper.entries) yield* verifyObject(entry.descriptor)
  const decoded = yield* readJson(StoredSelectionEvidence, status.descriptor)
  return Option.some(
    decoded._tag === 'SelectionEvidence'
      ? decoded
      : {
          _tag: 'SelectionEvidence' as const,
          latestAttempt: decoded,
          verdict:
            decoded._tag === 'Failed' ? null : { _tag: decoded._tag, action: decoded.action },
        },
  )
})
const publishStatus = Effect.fn('DataGraph.publishStatus')(function* (
  key: NodeKey,
  status: AttemptStatus,
) {
  const store = yield* GraphStore
  let verdict: typeof AttemptVerdict.Type | null =
    status._tag === 'Failed' ? null : { _tag: status._tag, action: status.action }
  if (status._tag === 'Failed') {
    const prior = yield* readSelectionEvidence(key)
    if (Option.isSome(prior) === true) verdict = prior.value.verdict
  }
  const descriptor = yield* writeJson(SelectionEvidence, {
    _tag: 'SelectionEvidence',
    latestAttempt: status,
    verdict,
  })
  const wrapper = yield* store.manifest(
    manifest({
      role: 'data-graph.selection-status',
      entries: [
        { role: 'status', descriptor },
        { role: 'action', descriptor: status.action },
        ...(verdict === null ? [] : [{ role: 'verdict-action', descriptor: verdict.action }]),
        ...(status.attempt === undefined ? [] : [{ role: 'attempt', descriptor: status.attempt }]),
        ...(status.materialization === undefined
          ? []
          : [{ role: 'materialization', descriptor: status.materialization }]),
      ],
    }),
  )
  yield* store.pin(attemptPin(key), wrapper)
})
/** Unsuccessful invocations are recorded without publishing a selected head or action pin. */
const recordAttempt = Effect.fn('DataGraph.recordAttempt')(function* (
  key: NodeKey,
  action: ContentDescriptor,
  statusTag: 'Failed' | 'Rejected',
  reason: string,
  receipts: ReadonlyArray<ContentDescriptor>,
) {
  const store = yield* GraphStore
  for (const descriptor of receipts) yield* verifyObject(descriptor)
  const status = yield* writeJson(Schema.Json, { _tag: statusTag, attemptId: randomUUID(), reason })
  const attempt = yield* store.manifest(
    manifest({
      role: 'data-graph.attempt',
      entries: [
        { role: 'action', descriptor: action },
        { role: 'status', descriptor: status },
        ...receipts.map((descriptor) => ({ role: 'receipt', descriptor })),
      ],
    }),
  )
  yield* publishStatus(key, { _tag: statusTag, action, reason, attempt })
  return attempt
})

/** Selected successful materialization and optional observation confirmation time. */
export const Head = Schema.TaggedStruct('Head', {
  schemaVersion: Schema.Literal(1),
  key: NodeKey,
  materialization: ContentDescriptor,
  action: ContentDescriptor,
  lastConfirmedAt: Schema.optional(Schema.Finite),
})
/** Decoded selection record; historical outputs remain independently addressable. */
export type Head = typeof Head.Type
/** Reads the small mutable selection record; immutable closure verification is separate. */
const readHeadSelection = Effect.fn('DataGraph.readHeadSelection')(function* (key: NodeKey) {
  const store = yield* GraphStore
  const pinned = yield* store.lookup(headPin(key))
  if (Option.isNone(pinned) === true) return Option.none<Head>()
  const wrapper = yield* readJson(ContentManifest, pinned.value)
  const record = wrapper.entries.find((entry) => entry.role === 'confirmation')
  if (wrapper.role !== 'data-graph.head' || record === undefined)
    return yield* new GraphError({ nodeId: nodeId(key), message: 'Invalid head manifest' })
  const head = yield* readJson(Head, record.descriptor)
  if (nodeId(head.key) !== nodeId(key))
    return yield* new GraphError({ nodeId: nodeId(key), message: 'Head identity mismatch' })
  const bound = wrapper.entries.find((entry) => entry.role === 'materialization')
  if (bound?.descriptor.digest !== head.materialization.digest)
    return yield* new GraphError({ nodeId: nodeId(key), message: 'Head materialization mismatch' })
  return Option.some(head)
})
/** Resolves a selected head and verifies its entire immutable materialization closure. */
export const getHead = Effect.fn('DataGraph.getHead')(function* (key: NodeKey) {
  const selected = yield* readHeadSelection(key)
  if (Option.isSome(selected))
    yield* readOutputs(selected.value.materialization, key.kind, selected.value.action)
  return selected
})
const selectHead = Effect.fn('DataGraph.selectHead')(function* (head: Head) {
  const store = yield* GraphStore
  const record = yield* writeJson(Head, head)
  const wrapper = yield* store.manifest(
    manifest({
      role: 'data-graph.head',
      entries: [
        { role: 'confirmation', descriptor: record },
        { role: 'materialization', descriptor: head.materialization },
      ],
    }),
  )
  yield* store.pin(headPin(head.key), wrapper)
  yield* publishStatus(head.key, {
    _tag: 'Accepted',
    action: head.action,
    materialization: head.materialization,
  })
})

/** Records reuse, execution changes or a rejected observation retaining its prior head. */
export type Outcome =
  | { readonly _tag: 'Reused' }
  | { readonly _tag: 'Executed'; readonly changedOutputs: ReadonlyArray<string> }
  | { readonly _tag: 'Rejected'; readonly attempt: ContentDescriptor }
/** A node's selected outputs and decision within the dependency-ordered pull trace. */
export interface NodeOutcome {
  readonly nodeId: string
  readonly kind: NodeKind
  readonly outcome: Outcome
  readonly materialization: ContentDescriptor
  readonly outputs: Readonly<Record<string, ContentDescriptor>>
}
/** Includes the requested output and all visited node decisions in dependency order. */
export interface MaterializeResult extends NodeOutcome {
  readonly output: ContentDescriptor
  readonly trace: ReadonlyArray<NodeOutcome>
}
/** Historical materializations retain their own output set across recipe upgrades. */
const readOutputs = Effect.fn('DataGraph.readOutputs')(function* (
  descriptor: ContentDescriptor,
  kind: NodeKind,
  action?: ContentDescriptor,
) {
  const record = yield* readJson(ContentManifest, descriptor)
  const boundAction = record.entries.find((entry) => entry.role === 'action')
  if (
    record.role !== 'data-graph.materialization' ||
    boundAction === undefined ||
    (action !== undefined && boundAction.descriptor.digest !== action.digest)
  ) {
    return yield* new GraphError({
      nodeId: kind,
      message: 'Invalid materialization or mismatched action',
    })
  }
  const actionRecord = yield* readJson(ContentManifest, boundAction.descriptor)
  if (actionRecord.role !== 'data-graph.action')
    return yield* new GraphError({ nodeId: kind, message: 'Invalid action manifest' })
  for (const entry of actionRecord.entries) yield* verifyObject(entry.descriptor)
  const outputs: Record<string, ContentDescriptor> = Object.create(null)
  for (const entry of record.entries) {
    yield* verifyObject(entry.descriptor)
    if (entry.role === 'output' && entry.logicalPath !== undefined) {
      if (Object.hasOwn(outputs, entry.logicalPath) === true)
        return yield* new GraphError({
          nodeId: kind,
          message: 'Duplicate output in materialization',
        })
      outputs[entry.logicalPath] = entry.descriptor
    }
  }
  return outputs
})

/** Current selections and cache hits must match the current declared output contract. */
const outputsOf = Effect.fn('DataGraph.outputsOf')(function* (
  descriptor: ContentDescriptor,
  node: NodeDef,
  action?: ContentDescriptor,
) {
  const outputs = yield* readOutputs(descriptor, node.kind, action)
  if (Object.keys(outputs).toSorted().join('\0') !== [...node.outputs].toSorted().join('\0'))
    return yield* new GraphError({
      nodeId: node.kind,
      message: 'Materialization does not match declared outputs',
    })
  return outputs
})

/** Validate each reference before identity-based memoization can hide a conflicting definition. */
const registerDefinition = ({
  definitions,
  node,
  id,
}: {
  definitions: Map<NodeKind, NodeDef>
  node: NodeDef
  id: string
}): GraphError | undefined => {
  const registered = definitions.get(node.kind)
  if (registered !== undefined && registered !== node)
    return new GraphError({ nodeId: id, message: 'Conflicting definitions for one node kind' })
  definitions.set(node.kind, node)
  return undefined
}

/** Parallel immutable work; explicit refresh IDs authorize observations. */
const materializeUnlocked = Effect.fn('DataGraph.materializeUnlocked')(function* (
  target: NodeRef,
  options: MaterializeOptions = {},
) {
  const store = yield* GraphStore
  const dependencies = new Map<string, ReadonlyArray<string>>()
  const completed = new Map<string, NodeOutcome>()
  const definitions = new Map<NodeKind, NodeDef>()
  const refresh = new Set(options.refresh ?? [])
  const concurrency = options.concurrency ?? 8
  if (!Number.isSafeInteger(concurrency) || concurrency < 1)
    return yield* new GraphError({ nodeId: nodeId({ kind: target.node.kind, scope: target.scope }), message: 'Concurrency must be a positive safe integer' })
  const slots = Semaphore.makeUnsafe(concurrency)
  let localLocks = customNodeWriters.get(store)
  if (localLocks === undefined) {
    localLocks = new Map()
    customNodeWriters.set(store, localLocks)
  }
  const locks = localLocks
  const visit = (reference: NodeRef, ancestors: ReadonlySet<string> = new Set()): Effect.Effect<NodeOutcome, GraphFailure, GraphStore> =>
    Effect.gen(function* () {
      const { node, scope } = reference
      const key = { kind: node.kind, scope }
      const id = nodeId(key)
      const invalid = (message: string) => new GraphError({ nodeId: id, message })
      if (node.outputs.includes(reference.output) === false)
        return yield* invalid(`Undeclared output: ${reference.output}`)
      if (
        node.outputs.length === 0 ||
        new Set(node.outputs).size !== node.outputs.length ||
        node.outputs.some(
          (name) => name.trim() !== name || name.length === 0 || name.includes('\0'),
        ) === true
      )
        return yield* invalid('Output names must be unique, non-empty, trimmed strings without NUL')
      const conflict = registerDefinition({ definitions, node, id })
      if (conflict !== undefined) return yield* conflict
      if (ancestors.has(id) === true) return yield* invalid('Declared dependency cycle')
      const previousResult = completed.get(id)
      if (previousResult !== undefined) return previousResult
      const path = new Set(ancestors).add(id)
      const inputs: Record<string, ContentDescriptor> = Object.create(null)
      const declared = node.inputs(scope)
      const upstreamIds: string[] = []
      yield* Effect.forEach(Object.keys(declared).toSorted(), (name) => Effect.gen(function* () {
        if (name.length === 0 || name.trim() !== name)
          return yield* invalid('Input names must be non-empty trimmed strings')
        const upstream = declared[name]
        if (upstream === undefined) return yield* invalid('Missing declared input')
        upstreamIds.push(nodeId({ kind: upstream.node.kind, scope: upstream.scope }))
        const resolved = yield* visit(upstream, path)
        const output = resolved.outputs[upstream.output]
        if (output === undefined) return yield* invalid('Missing upstream output')
        inputs[name] = output
      }), { concurrency: 'unbounded', discard: true })
      dependencies.set(id, upstreamIds)
      const recipe = node.recipe(scope)
      if (recipe.kind !== node.kind) return yield* invalid('Recipe kind must match node kind')
      const recipeDescriptor = descriptorForCanonicalJson({
        schema: Recipe,
        value: recipe,
        schemaVersion: 1,
      })
      const actionRecord = actionManifest({ recipe: recipeDescriptor, inputs })
      const action = descriptorForCanonicalJson({
        schema: ContentManifest,
        value: actionRecord,
        schemaVersion: 1,
      })
      const compute = Effect.gen(function* () {
        const completedResult = completed.get(id)
        if (completedResult !== undefined) return completedResult
        const commit = <TValue, TError, TEnvironment>(effect: Effect.Effect<TValue, TError, TEnvironment>) =>
          store.withWriteLock(Effect.gen(function* () {
            for (const [name, upstream] of Object.entries(declared)) {
              const current = yield* readHeadSelection({ kind: upstream.node.kind, scope: upstream.scope })
              if (Option.isNone(current))
                return yield* invalid('Upstream selection disappeared during execution')
              const materialization = yield* readJson(ContentManifest, current.value.materialization)
              const selectedOutput = materialization.entries.find(
                (entry) => entry.role === 'output' && entry.logicalPath === upstream.output,
              )?.descriptor
              if (selectedOutput === undefined ||
                  canonicalJsonString({ schema: ContentDescriptor, value: selectedOutput }) !==
                  canonicalJsonString({ schema: ContentDescriptor, value: inputs[name]! }))
                return yield* invalid('Upstream selection changed during execution; pull again')
            }
            return yield* effect
          }))
        const previous = yield* getHead(key)
        const finish = ({
          outcome,
          descriptor,
          outputs,
        }: {
          readonly outcome: Outcome
          readonly descriptor: ContentDescriptor
          readonly outputs: Readonly<Record<string, ContentDescriptor>>
        }): NodeOutcome => {
          const result = {
            nodeId: id,
            kind: node.kind,
            outcome,
            materialization: descriptor,
            outputs,
          }
          completed.set(id, result)
          return result
        }
        if (node._tag === 'Observe' && refresh.has(id) === false) {
          if (Option.isNone(previous) === true)
            return yield* invalid(
              'Observation requires an explicit refresh before its first selection',
            )
          if (previous.value.action.digest !== action.digest)
            return yield* invalid('Observation recipe or inputs changed; explicit refresh required')
          const outputs = yield* outputsOf(previous.value.materialization, node, action)
          return yield* commit(Effect.sync(() => finish({
            outcome: { _tag: 'Reused' },
            descriptor: previous.value.materialization,
            outputs,
          })))
        }
        if (node._tag === 'Derive') {
          const cached = yield* store.lookup(`data-graph/actions/${hex(action.digest)}`)
          if (Option.isSome(cached) === true) {
            const outputs = yield* outputsOf(cached.value, node, action)
            return yield* commit(Effect.gen(function* () {
              if (
                Option.isNone(previous) === true ||
                previous.value.action.digest !== action.digest ||
                previous.value.materialization.digest !== cached.value.digest
              )
                yield* selectHead(
                  Head.make({ schemaVersion: 1, key, action, materialization: cached.value }),
                )
              return finish({ outcome: { _tag: 'Reused' }, descriptor: cached.value, outputs })
            }))
          }
        }
        yield* writeJson(Recipe, recipe)
        yield* store.manifest(actionRecord)
        const execution = yield* node.execute({ scope, inputs }).pipe(Effect.result)
        if (execution._tag === 'Failure') {
          yield* store.withWriteLock(recordAttempt(key, action, 'Failed', String(execution.failure), []))
          return yield* execution.failure
        }
        if (execution.success._tag === 'Rejected') {
          const attempt = yield* store.withWriteLock(recordAttempt(
            key,
            action,
            'Rejected',
            execution.success.reason,
            execution.success.receipts,
          ))
          if (node._tag === 'Derive')
            return yield* invalid('Deterministic executor rejected its output; attempt recorded')
          if (Option.isNone(previous) === true)
            return yield* invalid(
              `Observation rejected without a selected head; attempt ${attempt.digest}`,
            )
          return finish({
            outcome: { _tag: 'Rejected', attempt },
            descriptor: previous.value.materialization,
            outputs: yield* readOutputs(previous.value.materialization, node.kind),
          })
        }
        const accepted = execution.success
        if (
          Object.keys(accepted.outputs).toSorted().join('\0') !==
          [...node.outputs].toSorted().join('\0')
        )
          return yield* invalid('Executor outputs must exactly match declared outputs')
        const outputs: Record<string, ContentDescriptor> = Object.create(null)
        for (const name of [...node.outputs].toSorted()) {
          const payload = accepted.outputs[name]
          if (payload === undefined) return yield* invalid('Missing executor output')
          if ('bytes' in payload)
            outputs[name] = yield* store.put(payload.bytes, payload.mediaType, payload.codec, payload.schemaVersion)
          else if ('path' in payload) {
            if (store.putFile === undefined) return yield* invalid('GraphStore does not support file outputs')
            outputs[name] = yield* store.putFile(payload)
          } else {
            if (store.putStream === undefined) return yield* invalid('GraphStore does not support stream outputs')
            outputs[name] = yield* store.putStream(payload)
          }
        }
        for (const descriptor of accepted.receipts) yield* verifyObject(descriptor)
        const descriptor = yield* store.manifest(
          manifest({
            role: 'data-graph.materialization',
            entries: [
              { role: 'action', descriptor: action },
              ...Object.keys(outputs)
                .toSorted()
                .map((name) => ({ role: 'output', logicalPath: name, descriptor: outputs[name]! })),
              ...accepted.receipts.map((receipt) => ({ role: 'receipt', descriptor: receipt })),
            ],
          }),
        )
        const priorOutputs: Record<string, ContentDescriptor> =
          Option.isSome(previous) === true
            ? yield* readOutputs(previous.value.materialization, node.kind)
            : Object.create(null)
        const changedOutputs = [...new Set([...Object.keys(outputs), ...Object.keys(priorOutputs)])]
          .toSorted()
          .filter((name) => outputs[name]?.digest !== priorOutputs[name]?.digest)
        yield* commit(Effect.gen(function* () {
          if (node._tag === 'Derive')
            yield* store.pin(`data-graph/actions/${hex(action.digest)}`, descriptor)
          yield* selectHead(
            Head.make({
              schemaVersion: 1,
              key,
              action,
              materialization: descriptor,
              ...(node._tag === 'Observe' ? { lastConfirmedAt: yield* Clock.currentTimeMillis } : {}),
            }),
          )
        }))
        return finish({
          outcome: { _tag: 'Executed', changedOutputs },
          descriptor: descriptor,
          outputs: outputs,
        })
      })
      const actionIdentity = `action:${action.digest}`
      const computation = node._tag === 'Derive'
        ? (store.withNodeLock === undefined
          ? withNodeLock(locks, actionIdentity, slots.withPermits(1)(compute))
          : store.withNodeLock(actionIdentity, slots.withPermits(1)(compute)))
        : slots.withPermits(1)(compute)
      return yield* (store.withNodeLock === undefined
        ? withNodeLock(locks, id, computation)
        : store.withNodeLock(id, computation))
    })
  const result = yield* visit(target)
  const output = result.outputs[target.output]
  if (output === undefined)
    return yield* new GraphError({ nodeId: result.nodeId, message: 'Missing requested output' })
  const trace: NodeOutcome[] = []
  const emitted = new Set<string>()
  const append = (id: string): void => {
    if (emitted.has(id)) return
    emitted.add(id)
    for (const upstream of dependencies.get(id) ?? []) append(upstream)
    trace.push(completed.get(id)!)
  }
  append(result.nodeId)
  return { ...result, output, trace } satisfies MaterializeResult
})

/** Parallelism bounds active node work, not recursive dependency traversal. */
export interface MaterializeOptions {
  readonly refresh?: ReadonlyArray<string>
  readonly concurrency?: number
}
/** Publishes verified successful selections through a single committing writer. */
export const materialize = Effect.fn('DataGraph.materialize')(function* (
  target: NodeRef,
  options: MaterializeOptions = {},
) {
  return yield* Effect.suspend(() =>
    materializeUnlocked(target, options).pipe(Effect.provideService(PullReads, new Map())),
  )
})

/** Read-only comparison of current action identity with the durable selected head. */
export interface SelectionStatus {
  readonly head: Option.Option<Head>
  readonly action: ContentDigest
  readonly acceptance: 'Missing' | 'Current' | 'StaleAction'
  readonly latestAttempt: Option.Option<AttemptStatus>
  readonly latestVerdict: Option.Option<typeof AttemptVerdict.Type>
}

/** Read-only policy status: never executes a graph or refreshes a confirmation. */
export const getSelectionStatus = Effect.fn('DataGraph.getSelectionStatus')(function* (
  target: NodeRef,
) {
  const store = yield* GraphStore
  const visiting = new Set<string>()
  const completed = new Map<string, SelectionStatus>()
  const definitions = new Map<NodeKind, NodeDef>()
  const visit = (reference: NodeRef): Effect.Effect<SelectionStatus, GraphFailure, GraphStore> =>
    Effect.gen(function* () {
      const { node, scope } = reference
      const key = { kind: node.kind, scope }
      const id = nodeId(key)
      const conflict = registerDefinition({ definitions, node, id })
      if (conflict !== undefined) return yield* conflict
      if (visiting.has(id) === true)
        return yield* new GraphError({ nodeId: id, message: 'Declared dependency cycle' })
      const prior = completed.get(id)
      if (prior !== undefined) return prior
      visiting.add(id)
      const inputs: Record<string, ContentDescriptor> = Object.create(null)
      let upstreamCurrent = true
      for (const [name, upstream] of Object.entries(node.inputs(scope))) {
        const status = yield* visit(upstream)
        if (Option.isNone(status.head) === true)
          return yield* new GraphError({ nodeId: id, message: 'Missing selected upstream' })
        const outputs = yield* readOutputs(status.head.value.materialization, upstream.node.kind)
        const output = outputs[upstream.output]
        if (output === undefined)
          return yield* new GraphError({ nodeId: id, message: 'Missing selected upstream output' })
        inputs[name] = output
        upstreamCurrent &&= status.acceptance === 'Current'
      }
      const action = actionKey({ recipe: node.recipe(scope), inputs: inputs })
      const head = yield* getHead(key)
      const evidence = yield* readSelectionEvidence(key)
      let latestAttempt = Option.none<AttemptStatus>()
      let latestVerdict = Option.none<typeof AttemptVerdict.Type>()
      if (Option.isSome(evidence) === true) {
        const decoded = evidence.value.latestAttempt
        const verdict = evidence.value.verdict
        latestVerdict = verdict === null ? Option.none() : Option.some(verdict)
        const actions =
          verdict === null || verdict.action.digest === decoded.action.digest
            ? [decoded.action]
            : [decoded.action, verdict.action]
        for (const descriptor of actions) {
          const attemptedAction = yield* readJson(ContentManifest, descriptor)
          if (attemptedAction.role !== 'data-graph.action')
            return yield* new GraphError({ nodeId: id, message: 'Invalid attempt action manifest' })
          for (const entry of attemptedAction.entries) yield* verifyObject(entry.descriptor)
        }
        if (decoded.attempt !== undefined) {
          const attempt = yield* readJson(ContentManifest, decoded.attempt)
          const boundAction = attempt.entries.find((entry) => entry.role === 'action')
          if (
            attempt.role !== 'data-graph.attempt' ||
            boundAction?.descriptor.digest !== decoded.action.digest
          )
            return yield* new GraphError({
              nodeId: id,
              message: 'Invalid attempt manifest or action binding',
            })
          for (const entry of attempt.entries) yield* verifyObject(entry.descriptor)
        }
        latestAttempt = Option.some(decoded)
      }
      const result: SelectionStatus = {
        head,
        action,
        latestAttempt,
        latestVerdict,
        acceptance:
          Option.isNone(head) === true
            ? 'Missing'
            : upstreamCurrent === true && head.value.action.digest === action
              ? 'Current'
              : 'StaleAction',
      }
      visiting.delete(id)
      completed.set(id, result)
      return result
    })
  return yield* store.withWriteLock(visit(target))
})

/** Allows publication only when the current selection has an unexpired confirmation. */
export const checkFreshness = ({
  status,
  now,
  maxAge,
}: {
  readonly status: SelectionStatus
  readonly now: number
  readonly maxAge: number
}): boolean =>
  status.acceptance === 'Current' &&
  !(
    Option.isSome(status.latestVerdict) &&
    status.latestVerdict.value._tag === 'Rejected' &&
    status.latestVerdict.value.action.digest === status.action
  ) &&
  Option.isSome(status.head) &&
  !isStale({ head: status.head.value, now: now, maxAge: maxAge })

/** Carries a consumer-defined priority tier without interpreting its meaning. */
export interface RefreshRequest<TTier = unknown> {
  readonly _tag: 'Refresh'
  readonly key: NodeKey
  readonly nodeId: string
  readonly overdueBy: number
  readonly tier: TTier
}
/** Missing confirmation timestamps are stale regardless of the age policy. */
export const isStale = ({
  head,
  now,
  maxAge,
}: {
  readonly head: Head
  readonly now: number
  readonly maxAge: number
}): boolean => head.lastConfirmedAt === undefined || now - head.lastConfirmedAt >= maxAge
/** Consumer-ranked opaque tiers first, then overdue age, then stable node identity. */
export const planRefresh = <TTier>({
  now,
  heads,
  policy,
  budget,
  compareTiers,
}: {
  readonly now: number
  readonly heads: ReadonlyArray<Head>
  readonly policy: (key: NodeKey) => { readonly tier: TTier; readonly maxAge: number }
  readonly compareTiers: (left: TTier, right: TTier) => number
  readonly budget: number
}): ReadonlyArray<RefreshRequest<TTier>> =>
  heads
    .flatMap((head): RefreshRequest<TTier>[] => {
      const { tier, maxAge } = policy(head.key)
      return isStale({ head: head, now: now, maxAge: maxAge }) === true
        ? [
            {
              _tag: 'Refresh',
              key: head.key,
              nodeId: nodeId(head.key),
              tier,
              overdueBy:
                head.lastConfirmedAt === undefined ? Infinity : now - head.lastConfirmedAt - maxAge,
            },
          ]
        : []
    })
    .toSorted(
      (left, right) =>
        compareTiers(left.tier, right.tier) ||
        right.overdueBy - left.overdueBy ||
        (left.nodeId < right.nodeId ? -1 : left.nodeId > right.nodeId ? 1 : 0),
    )
    .slice(0, Math.max(0, Math.floor(budget)))

/** Public graph operations share the same identity, publication and refresh contracts. */
export const DataGraph = {
  ref,
  materialize,
  nodeId,
  actionKey,
  nodeIdDigest,
  getHead,
  getSelectionStatus,
  checkFreshness,
  isStale,
  planRefresh,
} as const
