import { createHash } from 'node:crypto'
import { mkdtemp, readdir, rm, stat, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { Effect, Fiber } from 'effect'
import { describe, expect, it } from 'vitest'

import {
  ContentDescriptorMismatchError,
  ContentObjectMissingError,
  ContentStoreIoError,
  descriptorForBytes,
  getBytes,
  makeFileSystemContentStore,
  objectPathForDigest,
  putFile,
  putStream,
  utf8Bytes,
  verifyStored,
} from './mod.ts'

describe('streamed content-address storage', () => {
  it('ingests more than 100 MiB from bounded reusable chunks', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root })
    const hash = createHash('sha256')
    const chunkSize = 64 * 1024
    const chunkCount = 1617
    const stream = (async function* () {
      const chunk = new Uint8Array(chunkSize)
      for (let index = 0; index < chunkCount; index++) {
        chunk.fill(index % 251)
        hash.update(chunk)
        yield chunk
      }
    })()
    try {
      const descriptor = await Effect.runPromise(
        putStream({ store, stream, mediaType: 'application/octet-stream' }),
      )
      expect(descriptor.byteLength).toBe(chunkCount * chunkSize)
      expect(descriptor.byteLength).toBeGreaterThan(100 * 1024 * 1024)
      expect(descriptor.digest).toBe(`sha256:${hash.digest('hex')}`)
      expect((await stat(join(root, objectPathForDigest(descriptor.digest)))).size).toBe(
        descriptor.byteLength,
      )
      await Effect.runPromise(verifyStored({ store, descriptor }))
      expect((await readdir(root)).filter((name) => name.startsWith('.staging-'))).toEqual([])
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  }, 30_000)

  it('round-trips a file with expected content and metadata, including an empty stream', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root: join(root, 'store') })
    const path = join(root, 'source')
    const bytes = utf8Bytes('file payload')
    const expected = descriptorForBytes({ bytes, mediaType: 'text/plain', codec: 'utf8', schemaVersion: 1 })
    try {
      await writeFile(path, bytes)
      const descriptor = await Effect.runPromise(
        putFile({ store, path, mediaType: 'text/plain', codec: 'utf8', schemaVersion: 1, expected }),
      )
      expect(descriptor).toEqual(expected)
      expect(await Effect.runPromise(getBytes({ store, descriptor }))).toEqual(bytes)
      await Effect.runPromise(verifyStored({ store, descriptor }))
      const empty = await Effect.runPromise(putStream({
        store,
        stream: (async function* () {})(),
        mediaType: 'application/octet-stream',
      }))
      expect(empty.byteLength).toBe(0)
      await Effect.runPromise(verifyStored({ store, descriptor: empty }))
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  it('rejects digest and length mismatches without publishing or leaving staging files', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root })
    const bytes = utf8Bytes('actual')
    const actual = descriptorForBytes({ bytes, mediaType: 'text/plain' })
    const other = descriptorForBytes({ bytes: utf8Bytes('wrong!'), mediaType: 'text/plain' })
    try {
      for (const expected of [other, { ...actual, byteLength: actual.byteLength + 1 }]) {
        const result = await Effect.runPromise(putStream({
          store,
          stream: (async function* () { yield bytes })(),
          mediaType: 'text/plain',
          expected,
        }).pipe(Effect.result))
        expect(result._tag).toBe('Failure')
        if (result._tag === 'Failure') expect(result.failure).toBeInstanceOf(ContentDescriptorMismatchError)
        expect(await readdir(root)).toEqual([])
      }
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  it('cleans failed sources and preserves the original cause', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root })
    const cause = new Error('source failed')
    let closed = false
    const stream = (async function* () {
      try {
        yield utf8Bytes('partial')
        throw cause
      } finally {
        closed = true
      }
    })()
    try {
      const result = await Effect.runPromise(putStream({ store, stream, mediaType: 'text/plain' }).pipe(Effect.result))
      expect(result._tag).toBe('Failure')
      if (result._tag === 'Failure') {
        expect(result.failure).toBeInstanceOf(ContentStoreIoError)
        if (result.failure instanceof ContentStoreIoError) expect(result.failure.cause).toBe(cause)
      }
      expect(closed).toBe(true)
      expect(await readdir(root)).toEqual([])
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  it('closes the source and removes staged bytes on interruption', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root })
    const { promise: started, resolve: notifyStarted } = Promise.withResolvers<void>()
    let closed = false
    let reads = 0
    const stream: AsyncIterable<Uint8Array> = {
      [Symbol.asyncIterator]: () => ({
        next: async () => {
          if (reads++ === 0) return { done: false, value: utf8Bytes('partial') }
          notifyStarted()
          return Promise.withResolvers<IteratorResult<Uint8Array>>().promise
        },
        return: async () => { closed = true; return { done: true, value: undefined } },
      }),
    }
    try {
      await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const fiber = yield* putStream({ store, stream, mediaType: 'text/plain' }).pipe(Effect.forkScoped)
        yield* Effect.promise(() => started)
        yield* Fiber.interrupt(fiber)
      })))
      expect(closed).toBe(true)
      expect(await readdir(root)).toEqual([])
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  it('detects stored corruption and missing objects without reading whole files', async () => {
    const root = await mkdtemp(join(tmpdir(), 'content-address-stream-'))
    const store = makeFileSystemContentStore({ root })
    try {
      const descriptor = await Effect.runPromise(putStream({
        store,
        stream: (async function* () { yield utf8Bytes('original') })(),
        mediaType: 'text/plain',
      }))
      const path = join(root, objectPathForDigest(descriptor.digest))
      for (const corruption of ['tampered', 'short']) {
        await writeFile(path, corruption)
        const result = await Effect.runPromise(verifyStored({ store, descriptor }).pipe(Effect.result))
        expect(result._tag).toBe('Failure')
        if (result._tag === 'Failure') expect(result.failure).toBeInstanceOf(ContentDescriptorMismatchError)
      }
      await rm(path)
      const missing = await Effect.runPromise(verifyStored({ store, descriptor }).pipe(Effect.result))
      expect(missing._tag).toBe('Failure')
      if (missing._tag === 'Failure') expect(missing.failure).toBeInstanceOf(ContentObjectMissingError)
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })
})
