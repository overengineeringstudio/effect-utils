# @overeng/content-address

## Files and streams

`putBytes` and `getBytes` retain their existing in-memory API. For large content,
use `putStream({ store, stream, mediaType, codec?, schemaVersion?, expected? })`
or `putFile({ store, path, mediaType, codec?, schemaVersion?, expected? })`.
Both return an `Effect<ContentDescriptor, ContentStoreIoError |
ContentDescriptorMismatchError>` with no service requirements.

```ts
const descriptor = yield* putFile({
  store,
  path: '/data/export.bin',
  mediaType: 'application/octet-stream',
})
yield* verifyStored({ store, descriptor })
```

Streams are `AsyncIterable<Uint8Array>` values. Ingestion hashes SHA-256 and
counts bytes incrementally, staging on the store's filesystem before an atomic
rename. A chunk is fully consumed before requesting the next one; file reads
use a reusable 64 KiB buffer. No complete-file allocation is performed.
`expected`, when supplied, verifies digest and byte length before publication;
the returned descriptor uses the supplied media type, codec, and schema version.
Failed or interrupted ingestion removes its staging directory and closes owned
file handles. The source iterator is asked to return; a producer with a pending,
non-cancellable `next()` must manage cancellation of its own external work.
Source iteration failures retain their cause in `ContentStoreIoError`.

`verifyStored({ store, descriptor })` returns `Effect<void,
ContentStoreIoError | ContentObjectMissingError | ContentDescriptorMismatchError>`.
It reads and hashes the existing object with bounded memory, failing closed on
digest or length corruption. Unlike `hasBytes`, it verifies content, making it
suitable for cache reads that do not need an in-memory byte array.

## Vite SSR source consumption

Vite externalizes dependencies for SSR by default. When using source-staged
packages, configure Vite to transform both this package and its runtime:

```ts
ssr: {
  noExternal: ['@overeng/content-address', '@overeng/effect-rust'],
}
```

Include every other source-staged package that imports `@overeng/effect-rust` in
`ssr.noExternal` too. Otherwise Node loads `src/*.ts` from `node_modules` and fails
with `ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING`.
