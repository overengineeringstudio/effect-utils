import { describe, expect, it } from '@effect/vitest'
import { Cause, Effect, Exit, Fiber, Layer, Option, Schema, Stream } from 'effect'

import { echoAlpn, roundTrip } from './echo.ts'
import { IrohEndpoint } from './mod.ts'
const nativeLibraryPath = process.env.IROH_NATIVE_LIBRARY_PATH
const nativeOptions = nativeLibraryPath === undefined ? {} : { nativeLibraryPath }

// Real sockets/native code: no mocked transport and no test-clock timing claims.
describe('iroh native QUIC', () => {
  it.live(
    'exchanges versioned Schema messages over a bidirectional stream',
    () =>
      Effect.gen(function* () {
        const result = yield* roundTrip(nativeOptions)
        expect(result.received).toEqual(result.requests)
        expect(result.responses).toEqual(
          result.requests.map((request) => ({
            ...request,
            payload: { ...request.payload, _tag: 'Pong' },
          })),
        )
        expect(result.clientId).not.toBe(result.serverId)
        expect(result.selectedPath?.isIp).toBe(true)
        expect(result.selectedPath?.isRelay).toBe(false)
        yield* Effect.log('iroh e2e evidence', result)
      }).pipe(Effect.timeout('20 seconds')),
    25_000,
  )

  it.live(
    'authenticates the dialing endpoint identity and negotiates its ALPN',
    () =>
      Effect.gen(function* () {
        const server = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const client = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const incoming = yield* server.accept.pipe(Effect.forkScoped)
        yield* client.connect({ addr: yield* server.address, alpn: echoAlpn })
        const accepted = yield* Fiber.join(incoming)
        if (Option.isNone(accepted) === true)
          return yield* Effect.die('Expected incoming connection')
        expect(accepted.value.remoteId).toBe((yield* client.address).id)
        expect(accepted.value.alpn).toBe(echoAlpn)
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )

  it.live(
    'scoped Layer binds and interruption quiesces a pending native accept',
    () =>
      Effect.gen(function* () {
        const context = yield* Layer.build(
          IrohEndpoint.layer({ ...nativeOptions, alpns: [echoAlpn], preset: 'minimal' }),
        )
        const service = yield* IrohEndpoint.pipe(Effect.provideContext(context))
        expect((yield* service.address).id.length).toBeGreaterThan(0)
        const accepting = yield* service.accept.pipe(Effect.forkScoped)
        yield* Effect.yieldNow
        yield* Fiber.interrupt(accepting)
        expect(Option.isNone(yield* service.accept)).toBe(true)
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )
  it.live(
    'shares one stream across sequential raw frame readers with separate limits',
    () =>
      Effect.gen(function* () {
        const server = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const client = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const publicKey = yield* server.publicKey
        expect(publicKey.length).toBe(32)
        expect((yield* server.ticket).length).toBeGreaterThan(0)
        const incoming = yield* server.accept.pipe(Effect.forkScoped)
        const connection = yield* client.connect({ addr: yield* server.address, alpn: echoAlpn })
        const sent = yield* connection.openBi
        const accepted = yield* Fiber.join(incoming)
        if (Option.isNone(accepted) === true)
          return yield* Effect.die('Expected incoming connection')
        const receive = yield* accepted.value.acceptBi.pipe(Effect.forkScoped)
        const writer = sent.frames({ maxFrameBytes: 64 })
        yield* writer.send(new Uint8Array([1, 2]))
        yield* writer.send(new Uint8Array(40).fill(7))
        yield* writer.finish
        const bi = yield* Fiber.join(receive)
        const metadata = yield* bi.frames({ maxFrameBytes: 2 }).receive
        const body = yield* bi.frames({ maxFrameBytes: 64 }).receive
        const end = yield* bi.frames({ maxFrameBytes: 64 }).receive
        expect(Option.getOrThrow(metadata)).toEqual(new Uint8Array([1, 2]))
        expect(Option.getOrThrow(body)).toEqual(new Uint8Array(40).fill(7))
        expect(Option.isNone(end)).toBe(true)
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )

  it.live(
    'rejects an oversized frame before allocating or reading its payload',
    () =>
      Effect.gen(function* () {
        const server = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const client = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const incoming = yield* server.accept.pipe(Effect.forkScoped)
        const connection = yield* client.connect({ addr: yield* server.address, alpn: echoAlpn })
        const send = yield* connection.openBi
        const accepted = yield* Fiber.join(incoming)
        if (Option.isNone(accepted) === true)
          return yield* Effect.die('Expected incoming connection')
        const receive = yield* accepted.value.acceptBi.pipe(Effect.forkScoped)
        yield* Stream.make(new Uint8Array([0, 0, 4, 0])).pipe(Stream.run(send.write))
        const bi = yield* Fiber.join(receive)
        const result = yield* Stream.runCollect(
          bi.messages({ schema: Schema.String, maxFrameBytes: 32 }).read,
        ).pipe(Effect.result)
        expect(result._tag).toBe('Failure')
        if (result._tag === 'Failure') expect(result.failure._tag).toBe('IrohProtocolError')
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )

  it.live(
    'closes a stream with a pending read without waiting for its receive mutex',
    () =>
      Effect.gen(function* () {
        const server = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const client = yield* IrohEndpoint.make({
          ...nativeOptions,
          alpns: [echoAlpn],
          preset: 'minimal',
        })
        const incoming = yield* server.accept.pipe(Effect.forkScoped)
        const connection = yield* client.connect({ addr: yield* server.address, alpn: echoAlpn })
        const bi = yield* connection.openBi
        const accepted = yield* Fiber.join(incoming)
        if (Option.isNone(accepted) === true)
          return yield* Effect.die('Expected incoming connection')
        const receiving = yield* accepted.value.acceptBi.pipe(Effect.forkScoped)
        yield* Stream.make(new Uint8Array([0])).pipe(Stream.run(bi.write))
        yield* Fiber.join(receiving)
        // The peer keeps its send half open without sending any bytes.
        const reader = yield* bi.read.pipe(Stream.runDrain, Effect.exit, Effect.forkScoped)
        yield* Effect.yieldNow
        yield* bi.close.pipe(Effect.timeout('2 seconds'))
        const result = yield* Fiber.join(reader).pipe(Effect.timeout('2 seconds'))
        if (Exit.isFailure(result) === true) {
          expect(Cause.hasDies(result.cause)).toBe(false)
          const error = Cause.findErrorOption(result.cause)
          expect(Option.isSome(error)).toBe(true)
          if (Option.isSome(error) === true) expect(error.value._tag).toBe('IrohTransportError')
        }
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )

  it.live(
    'reports a truncated frame as a typed error without a scoped teardown defect',
    () =>
      Effect.gen(function* () {
        const result = yield* Effect.gen(function* () {
          const server = yield* IrohEndpoint.make({
            ...nativeOptions,
            alpns: [echoAlpn],
            preset: 'minimal',
          })
          const client = yield* IrohEndpoint.make({
            ...nativeOptions,
            alpns: [echoAlpn],
            preset: 'minimal',
          })
          const incoming = yield* server.accept.pipe(Effect.forkScoped)
          const connection = yield* client.connect({ addr: yield* server.address, alpn: echoAlpn })
          const send = yield* connection.openBi
          const accepted = yield* Fiber.join(incoming)
          if (Option.isNone(accepted) === true)
            return yield* Effect.die('Expected incoming connection')
          const receiving = yield* accepted.value.acceptBi.pipe(Effect.forkScoped)
          // Announce four payload bytes, send only one, then finish the raw sink with FIN.
          yield* Stream.make(new Uint8Array([0, 0, 0, 4, 34])).pipe(Stream.run(send.write))
          const bi = yield* Fiber.join(receiving)
          yield* Stream.runCollect(bi.messages({ schema: Schema.String }).read)
        }).pipe(Effect.scoped, Effect.exit)
        expect(Exit.isFailure(result)).toBe(true)
        if (Exit.isFailure(result) === true) {
          expect(Cause.hasDies(result.cause)).toBe(false)
          const error = Cause.findErrorOption(result.cause)
          expect(Option.isSome(error)).toBe(true)
          if (Option.isSome(error) === true) expect(error.value._tag).toBe('IrohTransportError')
        }
      }).pipe(Effect.timeout('10 seconds')),
    15_000,
  )
})
