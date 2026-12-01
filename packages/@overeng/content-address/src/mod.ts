import { createHash, randomBytes } from 'node:crypto'
import { type FileHandle, mkdir, mkdtemp, open, readFile, rename, rm, stat, writeFile } from 'node:fs/promises'
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'

import { Effect, Option, Schema } from 'effect'

import {
  canonicalJsonBytes,
  canonicalJsonCodec,
  canonicalJsonMediaType,
  canonicalJsonString,
  descriptorForBytes,
  hashBytes,
} from './bytes.ts'
import { ContentAddressEngine } from './engine.ts'
import {
  CasUri,
  Codec,
  ContentDescriptor,
  ContentDigest,
  ContentManifest,
  ContentPin,
  ContentStoreIoError,
  MediaType,
} from './schema.ts'
export { ContentAddressEngine, treeEntries } from './engine.ts'
export type { ContentAddressEngineApi, RustByteEngine, TreeEntry } from './engine.ts'

export * from './schema.ts'
export {
  canonicalJsonBytes,
  canonicalJsonCodec,
  canonicalJsonMediaType,
  canonicalJsonString,
  descriptorForBytes,
  descriptorForCanonicalJson,
  descriptorForUtf8,
  hashBytes,
  hashCanonicalJson,
  hashUtf8,
  utf8Bytes,
  utf8TextMediaType,
} from './bytes.ts'

const NonNegativeInt = Schema.Int.pipe(
  Schema.check(Schema.isBetween({ minimum: 0, maximum: Number.MAX_SAFE_INTEGER })),
)

/** Local filesystem-backed content store rooted at an absolute directory. */
export interface FileSystemContentStore {
  readonly _tag: 'FileSystemContentStore'
  readonly root: string
}

/** Raised by {@link verifyDescriptor} when bytes fail the descriptor's digest or byte-length check (fail-closed). */
export class ContentDescriptorMismatchError extends Schema.TaggedError<ContentDescriptorMismatchError>()(
  'ContentDescriptorMismatchError',
  {
    expectedDigest: ContentDigest,
    actualDigest: ContentDigest,
    expectedByteLength: NonNegativeInt,
    actualByteLength: NonNegativeInt,
    mediaType: MediaType,
    message: Schema.String,
  },
) {}

/** Raised when an object addressed by a descriptor is absent from the store. */
export class ContentObjectMissingError extends Schema.TaggedError<ContentObjectMissingError>()(
  'ContentObjectMissingError',
  {
    path: Schema.String,
    digest: ContentDigest,
    message: Schema.String,
  },
) {}

/** Raised when a mutable pin name has no record in the store. */
export class ContentPinMissingError extends Schema.TaggedError<ContentPinMissingError>()(
  'ContentPinMissingError',
  {
    name: Schema.String,
    path: Schema.String,
    message: Schema.String,
  },
) {}

/** Raised when a CAS URI and caller-provided descriptor identify different objects. */
export class CasUriDescriptorMismatchError extends Schema.TaggedError<CasUriDescriptorMismatchError>()(
  'CasUriDescriptorMismatchError',
  {
    uri: CasUri,
    expectedDigest: ContentDigest,
    uriDigest: ContentDigest,
    message: Schema.String,
  },
) {}

/** Raised when a `cas:` URI has the right scheme and algorithm but invalid object-path syntax. */
export class InvalidCasUriError extends Schema.TaggedError<InvalidCasUriError>()(
  'InvalidCasUriError',
  {
    uri: Schema.String,
    cause: Schema.Defect(),
    message: Schema.String,
  },
) {}

/** Raised when resolving a URI whose scheme is not `cas`. */
export class UnsupportedCasSchemeError extends Schema.TaggedError<UnsupportedCasSchemeError>()(
  'UnsupportedCasSchemeError',
  {
    uri: Schema.String,
    scheme: Schema.String,
    message: Schema.String,
  },
) {}

/** Raised when resolving a CAS URI whose digest algorithm is not supported. */
export class UnsupportedDigestAlgorithmError extends Schema.TaggedError<UnsupportedDigestAlgorithmError>()(
  'UnsupportedDigestAlgorithmError',
  {
    uri: Schema.String,
    algorithm: Schema.String,
    message: Schema.String,
  },
) {}

/** Raised when a pin name is empty, absolute, or contains unsafe path segments. */
export class UnsafePinNameError extends Schema.TaggedError<UnsafePinNameError>()(
  'UnsafePinNameError',
  {
    name: Schema.String,
    message: Schema.String,
  },
) {}

/** Raised when a pin target is not a canonical JSON ContentManifest descriptor. */
export class InvalidManifestDescriptorError extends Schema.TaggedError<InvalidManifestDescriptorError>()(
  'InvalidManifestDescriptorError',
  {
    digest: ContentDigest,
    mediaType: MediaType,
    codec: Schema.optional(Codec),
    schemaVersion: Schema.optional(NonNegativeInt),
    message: Schema.String,
  },
) {}

/** Raised when a pin file cannot be decoded as a versioned ContentPin record. */
export class InvalidPinRecordError extends Schema.TaggedError<InvalidPinRecordError>()(
  'InvalidPinRecordError',
  {
    name: Schema.String,
    path: Schema.String,
    cause: Schema.Defect(),
    message: Schema.String,
  },
) {}

/** Raised when descriptor-addressed manifest bytes cannot be decoded as a ContentManifest. */
export class InvalidManifestRecordError extends Schema.TaggedError<InvalidManifestRecordError>()(
  'InvalidManifestRecordError',
  {
    digest: ContentDigest,
    cause: Schema.Defect(),
    message: Schema.String,
  },
) {}

/** Error union for filesystem-backed content-address store operations. */
export type ContentAddressError =
  | ContentDescriptorMismatchError
  | ContentObjectMissingError
  | ContentPinMissingError
  | ContentStoreIoError
  | CasUriDescriptorMismatchError
  | InvalidCasUriError
  | UnsupportedCasSchemeError
  | UnsupportedDigestAlgorithmError
  | UnsafePinNameError
  | InvalidManifestDescriptorError
  | InvalidPinRecordError
  | InvalidManifestRecordError

const textDecoder = new TextDecoder()
const decodeDigest = Schema.decodeUnknownSync(ContentDigest)
const decodeCasUri = Schema.decodeUnknownSync(CasUri)

/** Re-hash bytes and fail with {@link ContentDescriptorMismatchError} if digest or byte length disagree with the descriptor. */
export const verifyDescriptor = Effect.fn('ContentAddress.verifyDescriptor')(function* ({
  descriptor,
  bytes,
}: {
  readonly descriptor: ContentDescriptor
  readonly bytes: Uint8Array
}) {
  const selected = yield* Effect.serviceOption(ContentAddressEngine)
  const actualDigest =
    Option.isSome(selected) === true ? selected.value.hashBytes(bytes) : hashBytes(bytes)
  if (actualDigest !== descriptor.digest || bytes.byteLength !== descriptor.byteLength) {
    return yield* new ContentDescriptorMismatchError({
      expectedDigest: descriptor.digest,
      actualDigest,
      expectedByteLength: descriptor.byteLength,
      actualByteLength: bytes.byteLength,
      mediaType: descriptor.mediaType,
      message: 'Content bytes do not match descriptor digest or byte length',
    })
  }
})

/** Derive a fan-out object-store path (`sha256/<first 2 hex>/<rest>`) from a digest, splitting on the first hex byte to avoid huge flat dirs. */
export const objectPathForDigest = (digest: ContentDigest | string): string => {
  const hex = Schema.decodeSync(ContentDigest)(digest).slice('sha256:'.length)
  return `sha256/${hex.slice(0, 2)}/${hex.slice(2)}`
}

/** Convert a fan-out object path back into its branded SHA-256 digest. */
export const digestForObjectPath = (objectPath: string): ContentDigest => {
  const match = /^sha256\/([a-f0-9]{2})\/([a-f0-9]{62})$/.exec(objectPath)
  if (match === null) {
    throw new Error(`Invalid content-address object path: ${objectPath}`)
  }
  return decodeDigest(`sha256:${match[1]}${match[2]}`)
}

/** Convert a digest into its stable `cas:` retrieval URI. */
export const casUriForDigest = (digest: ContentDigest | string): CasUri =>
  decodeCasUri(`cas:${objectPathForDigest(digest)}`)

/** Convert a content descriptor into the `cas:` URI for its digest. */
export const casUriForDescriptor = (descriptor: ContentDescriptor): CasUri =>
  casUriForDigest(descriptor.digest)

/** Extract the fan-out object path from a valid CAS URI. */
export const objectPathForCasUri = (uri: CasUri | string): string =>
  decodeCasUri(uri).slice('cas:'.length)

/** Extract the SHA-256 content digest from a valid CAS URI. */
export const digestForCasUri = (uri: CasUri | string): ContentDigest =>
  digestForObjectPath(objectPathForCasUri(uri))

const decodeCasUriEffect = Effect.fn('ContentAddress.decodeCasUri')(function* ({
  uri,
}: {
  readonly uri: CasUri | string
}) {
  const raw = String(uri)
  const schemeIndex = raw.indexOf(':')
  const scheme = schemeIndex === -1 ? '' : raw.slice(0, schemeIndex)
  if (scheme !== 'cas') {
    return yield* new UnsupportedCasSchemeError({
      uri: raw,
      scheme,
      message: 'Only cas: artifact URIs are supported',
    })
  }
  const algorithm = raw.slice('cas:'.length).split('/', 1)[0] ?? ''
  if (algorithm !== 'sha256') {
    return yield* new UnsupportedDigestAlgorithmError({
      uri: raw,
      algorithm,
      message: 'Only sha256 CAS object paths are supported',
    })
  }
  return yield* Effect.try({
    try: () => decodeCasUri(uri),
    catch: (cause) =>
      new InvalidCasUriError({
        uri: raw,
        cause,
        message: 'CAS URI must match cas:sha256/<first-byte>/<remaining-31-bytes>',
      }),
  })
})

/** Construct a filesystem store rooted at an absolute version of `root`. */
export const makeFileSystemContentStore = ({
  root,
}: {
  readonly root: string
}): FileSystemContentStore => ({ _tag: 'FileSystemContentStore', root: resolve(root) })

const safeJoin = ({
  root,
  relativePath,
}: {
  readonly root: string
  readonly relativePath: string
}) => {
  const fullPath = resolve(root, relativePath)
  const back = relative(root, fullPath)
  if (
    back === '' ||
    back === '..' ||
    back.startsWith(`..${sep}`) === true ||
    isAbsolute(back) === true
  ) {
    throw new Error(`Path escapes content store root: ${relativePath}`)
  }
  return fullPath
}

const objectPathForStore = ({
  store,
  descriptor,
}: {
  readonly store: FileSystemContentStore
  readonly descriptor: ContentDescriptor
}): string => safeJoin({ root: store.root, relativePath: objectPathForDigest(descriptor.digest) })

const catchIo =
  ({ operation, path }: { readonly operation: string; readonly path: string }) =>
  (cause: unknown) =>
    new ContentStoreIoError({
      operation,
      path,
      cause,
      message: `Content-address store ${operation} failed for ${path}`,
    })

const writeFileAtomic = Effect.fn('ContentAddress.writeFileAtomic')(function* ({
  path,
  bytes,
}: {
  readonly path: string
  readonly bytes: Uint8Array | string
}) {
  const tempPath = `${path}.tmp-${process.pid}-${randomBytes(8).toString('hex')}`
  yield* Effect.tryPromise({
    try: () => mkdir(dirname(path), { recursive: true }),
    catch: catchIo({ operation: 'mkdir', path: dirname(path) }),
  })
  yield* Effect.tryPromise({
    try: () => writeFile(tempPath, bytes),
    catch: catchIo({ operation: 'write', path: tempPath }),
  }).pipe(
    Effect.tapError(() =>
      Effect.tryPromise({
        try: () => rm(tempPath, { force: true }),
        catch: catchIo({ operation: 'cleanup', path: tempPath }),
      }).pipe(Effect.ignore),
    ),
  )
  yield* Effect.tryPromise({
    try: () => rename(tempPath, path),
    catch: catchIo({ operation: 'rename', path }),
  }).pipe(
    Effect.tapError(() =>
      Effect.tryPromise({
        try: () => rm(tempPath, { force: true }),
        catch: catchIo({ operation: 'cleanup', path: tempPath }),
      }).pipe(Effect.ignore),
    ),
  )
})

const verifyManifestDescriptor = Effect.fn('ContentAddress.verifyManifestDescriptor')(function* ({
  descriptor,
}: {
  readonly descriptor: ContentDescriptor
}) {
  if (
    descriptor.mediaType !== canonicalJsonMediaType ||
    descriptor.codec !== canonicalJsonCodec ||
    descriptor.schemaVersion !== 1
  ) {
    return yield* new InvalidManifestDescriptorError({
      digest: descriptor.digest,
      mediaType: descriptor.mediaType,
      ...(descriptor.codec === undefined ? {} : { codec: descriptor.codec }),
      ...(descriptor.schemaVersion === undefined
        ? {}
        : { schemaVersion: descriptor.schemaVersion }),
      message: 'Manifest pins must target canonical JSON ContentManifest descriptors',
    })
  }
})

const decodeContentPinJson = Schema.decodeUnknownSync(Schema.fromJsonString(ContentPin))
const decodeContentManifestJson = Schema.decodeUnknownSync(Schema.fromJsonString(ContentManifest))

/** Store bytes under their descriptor-derived object path and return the descriptor. */
export const putBytes = Effect.fn('ContentAddress.putBytes')(function* ({
  store,
  bytes,
  mediaType,
  codec,
  schemaVersion,
}: {
  readonly store: FileSystemContentStore
  readonly bytes: Uint8Array
  readonly mediaType: MediaType | string
  readonly codec?: Codec | string
  readonly schemaVersion?: number
}) {
  const selected = yield* Effect.serviceOption(ContentAddressEngine)
  const describe =
    Option.isSome(selected) === true ? selected.value.descriptorForBytes : descriptorForBytes
  const descriptor = describe({
    bytes,
    mediaType,
    ...(codec === undefined ? {} : { codec }),
    ...(schemaVersion === undefined ? {} : { schemaVersion }),
  })
  yield* writeFileAtomic({ path: objectPathForStore({ store, descriptor }), bytes })
  return descriptor
})

/** Metadata used when ingesting a stream or file. `expected` checks the digest and byte length. */
export interface ContentIngestOptions {
  readonly store: FileSystemContentStore
  readonly mediaType: MediaType | string
  readonly codec?: Codec | string
  readonly schemaVersion?: number
  readonly expected?: ContentDescriptor
}

const decodeDescriptor = Schema.decodeUnknownSync(ContentDescriptor)

const verifyDigest = ({
  descriptor,
  actualDigest,
  actualByteLength,
}: {
  readonly descriptor: ContentDescriptor
  readonly actualDigest: ContentDigest
  readonly actualByteLength: number
}): Effect.Effect<void, ContentDescriptorMismatchError> =>
  actualDigest === descriptor.digest && actualByteLength === descriptor.byteLength
    ? Effect.void
    : Effect.fail(
        new ContentDescriptorMismatchError({
          expectedDigest: descriptor.digest,
          actualDigest,
          expectedByteLength: descriptor.byteLength,
          actualByteLength,
          mediaType: descriptor.mediaType,
          message: 'Content bytes do not match descriptor digest or byte length',
        }),
      )

const closeFile = (file: FileHandle) =>
  Effect.tryPromise({
    try: () => file.close(),
    catch: catchIo({ operation: 'close', path: String(file.fd) }),
  }).pipe(Effect.orDie)

const fileChunks = async function* (file: FileHandle): AsyncGenerator<Uint8Array> {
  const buffer = new Uint8Array(64 * 1024)
  while (true) {
    const { bytesRead } = await file.read(buffer, 0, buffer.byteLength, null)
    if (bytesRead === 0) return
    yield buffer.subarray(0, bytesRead)
  }
}

/** Stage and incrementally hash a stream, publishing only complete, verified bytes by atomic rename. */
export const putStream = Effect.fn('ContentAddress.putStream')(
  ({
    store,
    stream,
    mediaType,
    codec,
    schemaVersion,
    expected,
  }: ContentIngestOptions & {
    readonly stream: AsyncIterable<Uint8Array>
  }): Effect.Effect<ContentDescriptor, ContentStoreIoError | ContentDescriptorMismatchError> =>
    Effect.scoped(
      Effect.gen(function* () {
        yield* Effect.tryPromise({
          try: () => mkdir(store.root, { recursive: true }),
          catch: catchIo({ operation: 'mkdir', path: store.root }),
        })
        const staging = yield* Effect.acquireRelease(
          Effect.tryPromise({
            try: () => mkdtemp(join(store.root, '.staging-')),
            catch: catchIo({ operation: 'stage', path: store.root }),
          }),
          (path) =>
            Effect.tryPromise({
              try: () => rm(path, { recursive: true, force: true }),
              catch: catchIo({ operation: 'cleanup', path }),
            }).pipe(Effect.orDie),
        )
        const stagedPath = join(staging, 'object')
        const hash = createHash('sha256')
        let byteLength = 0
        yield* Effect.scoped(
          Effect.gen(function* () {
            const file = yield* Effect.acquireRelease(
              Effect.tryPromise({
                try: () => open(stagedPath, 'wx'),
                catch: catchIo({ operation: 'open', path: stagedPath }),
              }),
              closeFile,
            )
            let nextPending = false
            const iterator = yield* Effect.acquireRelease(
              Effect.try({
                try: () => stream[Symbol.asyncIterator](),
                catch: catchIo({ operation: 'stream', path: stagedPath }),
              }),
              (iterator) =>
                Effect.tryPromise({
                  try: async () => {
                    const closing = iterator.return?.()
                    // An async generator may queue return() behind a non-cancellable next().
                    // Do not let a caller-owned producer prevent our file/staging cleanup.
                    if (nextPending === true) {
                      void closing?.catch(() => {})
                    } else {
                      await closing
                    }
                  },
                  catch: catchIo({ operation: 'stream-close', path: stagedPath }),
                }).pipe(Effect.orDie),
            )
            while (true) {
              const next = yield* Effect.tryPromise({
                try: async () => {
                  nextPending = true
                  try {
                    return await iterator.next()
                  } finally {
                    nextPending = false
                  }
                },
                catch: catchIo({ operation: 'stream', path: stagedPath }),
              })
              if (next.done === true) break
              const chunk = next.value
              // Settle writes before closing the handle on interruption; handle partial writes.
              yield* Effect.tryPromise({
                try: async () => {
                  let offset = 0
                  while (offset < chunk.byteLength) {
                    const { bytesWritten } = await file.write(
                      chunk, offset, chunk.byteLength - offset, null,
                    )
                    if (bytesWritten === 0) throw new Error('Content store write made no progress')
                    offset += bytesWritten
                  }
                },
                catch: catchIo({ operation: 'write', path: stagedPath }),
              }).pipe(Effect.uninterruptible)
              hash.update(chunk)
              byteLength += chunk.byteLength
            }
          }),
        )
        const digest = decodeDigest(`sha256:${hash.digest('hex')}`)
        if (expected !== undefined) {
          yield* verifyDigest({ descriptor: expected, actualDigest: digest, actualByteLength: byteLength })
        }
        const descriptor = decodeDescriptor({
          _tag: 'ContentDescriptor',
          digest,
          byteLength,
          mediaType,
          ...(codec === undefined ? {} : { codec }),
          ...(schemaVersion === undefined ? {} : { schemaVersion }),
        })
        const path = objectPathForStore({ store, descriptor })
        yield* Effect.tryPromise({
          try: () => mkdir(dirname(path), { recursive: true }),
          catch: catchIo({ operation: 'mkdir', path: dirname(path) }),
        })
        yield* Effect.tryPromise({
          try: () => rename(stagedPath, path),
          catch: catchIo({ operation: 'rename', path }),
        }).pipe(Effect.uninterruptible)
        return descriptor
      }),
    ),
)

/** Ingest a file with bounded read buffers, closing the owned source handle on every exit. */
export const putFile = Effect.fn('ContentAddress.putFile')(
  ({
    path,
    ...options
  }: ContentIngestOptions & {
    readonly path: string
  }): Effect.Effect<ContentDescriptor, ContentStoreIoError | ContentDescriptorMismatchError> =>
    Effect.scoped(
      Effect.gen(function* () {
        const file = yield* Effect.acquireRelease(
          Effect.tryPromise({
            try: () => open(path, 'r'),
            catch: catchIo({ operation: 'open', path }),
          }),
          closeFile,
        )
        return yield* putStream({ ...options, stream: fileChunks(file) })
      }),
    ),
)

/** Stream and verify a stored object without allocating its complete contents. */
export const verifyStored = Effect.fn('ContentAddress.verifyStored')(
  ({
    store,
    descriptor,
  }: {
    readonly store: FileSystemContentStore
    readonly descriptor: ContentDescriptor
  }): Effect.Effect<void, ContentStoreIoError | ContentObjectMissingError | ContentDescriptorMismatchError> =>
    Effect.scoped(
      Effect.gen(function* () {
        const path = objectPathForStore({ store, descriptor })
        const file = yield* Effect.acquireRelease(
          Effect.tryPromise({
            try: () => open(path, 'r'),
            catch: (cause) =>
              typeof cause === 'object' && cause !== null && 'code' in cause && cause.code === 'ENOENT'
                ? new ContentObjectMissingError({
                    path,
                    digest: descriptor.digest,
                    message: `Content object is missing for digest ${descriptor.digest}`,
                  })
                : catchIo({ operation: 'open', path })(cause),
          }),
          closeFile,
        )
        const hash = createHash('sha256')
        let byteLength = 0
        const buffer = new Uint8Array(64 * 1024)
        while (true) {
          const { bytesRead } = yield* Effect.tryPromise({
            try: () => file.read(buffer, 0, buffer.byteLength, null),
            catch: catchIo({ operation: 'read', path }),
          }).pipe(Effect.uninterruptible)
          if (bytesRead === 0) break
          hash.update(buffer.subarray(0, bytesRead))
          byteLength += bytesRead
        }
        yield* verifyDigest({
          descriptor,
          actualDigest: decodeDigest(`sha256:${hash.digest('hex')}`),
          actualByteLength: byteLength,
        })
      }),
    ),
)

/** Read bytes for a descriptor and fail closed if the object content no longer matches. */
export const getBytes = Effect.fn('ContentAddress.getBytes')(function* ({
  store,
  descriptor,
}: {
  readonly store: FileSystemContentStore
  readonly descriptor: ContentDescriptor
}) {
  const path = objectPathForStore({ store, descriptor })
  const bytes = yield* Effect.tryPromise({
    try: () => readFile(path),
    catch: (cause) => {
      const code =
        typeof cause === 'object' && cause !== null && 'code' in cause ? cause.code : undefined
      if (code === 'ENOENT') {
        return new ContentObjectMissingError({
          path,
          digest: descriptor.digest,
          message: `Content object is missing for digest ${descriptor.digest}`,
        })
      }
      return catchIo({ operation: 'read', path })(cause)
    },
  })
  const normalizedBytes = new Uint8Array(bytes)
  yield* verifyDescriptor({ descriptor, bytes: normalizedBytes })
  return normalizedBytes
})

/** Check whether the descriptor-addressed object currently exists as a file. */
export const hasBytes = Effect.fn('ContentAddress.hasBytes')(function* ({
  store,
  descriptor,
}: {
  readonly store: FileSystemContentStore
  readonly descriptor: ContentDescriptor
}) {
  const path = objectPathForStore({ store, descriptor })
  return yield* Effect.tryPromise({
    try: async () => {
      try {
        const entry = await stat(path)
        return entry.isFile()
      } catch (cause) {
        const code =
          typeof cause === 'object' && cause !== null && 'code' in cause ? cause.code : undefined
        if (code === 'ENOENT') return false
        throw cause
      }
    },
    catch: catchIo({ operation: 'stat', path }),
  })
})

/** Resolve a CAS URI only when it agrees with the expected descriptor, then read the bytes. */
export const resolveCasUri = Effect.fn('ContentAddress.resolveCasUri')(function* ({
  store,
  uri,
  descriptor,
}: {
  readonly store: FileSystemContentStore
  readonly uri: CasUri | string
  readonly descriptor: ContentDescriptor
}) {
  const decodedUri = yield* decodeCasUriEffect({ uri })
  const uriDigest = digestForCasUri(decodedUri)
  if (uriDigest !== descriptor.digest) {
    return yield* new CasUriDescriptorMismatchError({
      uri: decodedUri,
      expectedDigest: descriptor.digest,
      uriDigest,
      message: 'CAS URI object path does not match descriptor digest',
    })
  }
  return yield* getBytes({ store, descriptor })
})

/** Store a canonical JSON ContentManifest and return its content descriptor. */
export const putManifest = Effect.fn('ContentAddress.putManifest')(function* ({
  store,
  manifest,
}: {
  readonly store: FileSystemContentStore
  readonly manifest: ContentManifest
}) {
  return yield* putBytes({
    store,
    bytes: canonicalJsonBytes({ schema: ContentManifest, value: manifest }),
    mediaType: canonicalJsonMediaType,
    codec: canonicalJsonCodec,
    schemaVersion: manifest.schemaVersion,
  })
})

const pinPathForName = Effect.fn('ContentAddress.pinPathForName')(function* ({
  store,
  name,
}: {
  readonly store: FileSystemContentStore
  readonly name: string
}) {
  if (
    name.trim() === '' ||
    name.includes('\0') === true ||
    name.split(/[\\/]/u).some((part) => part === '..' || part === '.' || part === '') === true
  ) {
    return yield* new UnsafePinNameError({
      name,
      message: 'Pin names must be non-empty relative paths without empty or parent segments',
    })
  }
  return safeJoin({ root: join(store.root, 'pins'), relativePath: name.split(/[\\/]/u).join(sep) })
})

/** Atomically update a mutable pin name to point at an immutable manifest descriptor. */
export const pinManifest = Effect.fn('ContentAddress.pinManifest')(function* ({
  store,
  name,
  manifestDescriptor,
}: {
  readonly store: FileSystemContentStore
  readonly name: string
  readonly manifestDescriptor: ContentDescriptor
}) {
  const path = yield* pinPathForName({ store, name })
  yield* verifyManifestDescriptor({ descriptor: manifestDescriptor })
  const manifestBytes = yield* getBytes({ store, descriptor: manifestDescriptor })
  yield* Effect.try({
    try: () => {
      const source = textDecoder.decode(manifestBytes)
      const manifest = decodeContentManifestJson(source)
      if (source !== canonicalJsonString({ schema: ContentManifest, value: manifest })) {
        throw new Error('Manifest JSON is not canonical')
      }
    },
    catch: (cause) =>
      new InvalidManifestRecordError({
        digest: manifestDescriptor.digest,
        cause,
        message: 'Manifest descriptor bytes are not a valid ContentManifest JSON document',
      }),
  })
  const pin = ContentPin.make({ schemaVersion: 1, target: manifestDescriptor })
  yield* writeFileAtomic({
    path,
    bytes: `${canonicalJsonString({ schema: ContentPin, value: pin })}\n`,
  })
})

/** Read and validate the manifest descriptor currently addressed by a pin name. */
export const getPinnedManifestDescriptor = Effect.fn('ContentAddress.getPinnedManifestDescriptor')(
  function* ({ store, name }: { readonly store: FileSystemContentStore; readonly name: string }) {
    const path = yield* pinPathForName({ store, name })
    const source = yield* Effect.tryPromise({
      try: () => readFile(path, 'utf8'),
      catch: (cause) => {
        const code =
          typeof cause === 'object' && cause !== null && 'code' in cause ? cause.code : undefined
        if (code === 'ENOENT') {
          return new ContentPinMissingError({
            name,
            path,
            message: `Content pin is missing for ${name}`,
          })
        }
        return catchIo({ operation: 'read-pin', path })(cause)
      },
    })
    const pin = yield* Effect.try({
      try: () => decodeContentPinJson(source),
      catch: (cause) =>
        new InvalidPinRecordError({
          name,
          path,
          cause,
          message: 'Pin record is not a valid ContentPin JSON document',
        }),
    })
    yield* verifyManifestDescriptor({ descriptor: pin.target })
    return pin.target
  },
)

/** Check whether a valid pin path exists as a file without decoding its contents. */
export const hasPin = Effect.fn('ContentAddress.hasPin')(function* ({
  store,
  name,
}: {
  readonly store: FileSystemContentStore
  readonly name: string
}) {
  const path = yield* pinPathForName({ store, name })
  return yield* Effect.tryPromise({
    try: async () => {
      try {
        const entry = await stat(path)
        return entry.isFile()
      } catch (cause) {
        const code =
          typeof cause === 'object' && cause !== null && 'code' in cause ? cause.code : undefined
        if (code === 'ENOENT') return false
        throw cause
      }
    },
    catch: catchIo({ operation: 'stat', path }),
  })
})
