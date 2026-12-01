import { createRequire } from 'node:module'

import type * as Native from '@number0/iroh'
import type { Scope } from 'effect'
import { Cause, Context, Effect, Layer, Option, Schema, Sink, Stream } from 'effect'

/** Serializable addressing hints; the public key remains the authenticated identity. */
export const NodeAddr = Schema.Struct({
  id: Schema.NonEmptyString,
  relayUrl: Schema.optional(Schema.String),
  directAddresses: Schema.Array(Schema.NonEmptyString),
}).annotate({ identifier: 'Iroh.NodeAddr' })
/** The decoded addressing hints for an authenticated endpoint. */
export type NodeAddr = typeof NodeAddr.Type

/** Native module loading or endpoint binding failed. */
export class IrohInitError extends Schema.TaggedError<IrohInitError>()('IrohInitError', {
  message: Schema.String,
  cause: Schema.Defect(),
}) {}

/** An operation on an endpoint, connection, or stream failed. */
export class IrohTransportError extends Schema.TaggedError<IrohTransportError>()(
  'IrohTransportError',
  {
    operation: Schema.String,
    message: Schema.String,
    cause: Schema.Defect(),
  },
) {}

/** A frame or its Schema payload violated the protocol. */
export class IrohProtocolError extends Schema.TaggedError<IrohProtocolError>()(
  'IrohProtocolError',
  {
    operation: Schema.String,
    message: Schema.String,
    cause: Schema.Defect(),
  },
) {}

/** Endpoint configuration. The default preset enables n0 relays and discovery. */
export interface EndpointOptions {
  readonly alpns: readonly string[]
  readonly preset?: 'n0' | 'minimal'
  readonly bindAddr?: string
  readonly secretKey?: Uint8Array
  /** Explicit rebuilt native module; avoids the global NAPI-RS override. */
  readonly nativeLibraryPath?: string
}

const encoder = new TextEncoder()
const transportError = ({ operation, cause }: { operation: string; cause: unknown }) =>
  new IrohTransportError({
    operation,
    message: `iroh ${operation} failed`,
    cause,
  })
const closeConnection = (connection: Native.Connection) => connection.close(0n, [])

/**
 * Upstream promises have no AbortSignal. Interruption closes their owning
 * connection (or endpoint for accept/connect), then waits for native settlement.
 * This is intentionally stronger than silently abandoning a live Rust future.
 */
const nativeCall = <A>({
  operation,
  start,
  cancel,
  releaseLate,
}: {
  operation: string
  start: () => Promise<A>
  cancel: () => void | Promise<void>
  releaseLate?: (value: A) => void | Promise<void>
}): Effect.Effect<A, IrohTransportError> =>
  Effect.callback<A, IrohTransportError>((resume) => {
    let promise: Promise<A>
    try {
      promise = start()
    } catch (cause) {
      resume(Effect.fail(transportError({ operation, cause })))
      return
    }
    let interrupted = false
    promise.then(
      (value) => {
        if (interrupted === false) resume(Effect.succeed(value))
      },
      (cause) => {
        if (interrupted === false) resume(Effect.fail(transportError({ operation, cause })))
      },
    )
    return Effect.promise(async () => {
      interrupted = true
      await cancel()
      await promise.then(
        async (value) => {
          await releaseLate?.(value)
        },
        () => {},
      )
    })
  })

/** One bidirectional QUIC stream. Choose raw bytes OR a message codec per half. */
export interface IrohBiStream {
  readonly read: Stream.Stream<Uint8Array, IrohTransportError>
  /** Writes are backpressured; successful upstream completion sends QUIC FIN. */
  readonly write: Sink.Sink<void, Uint8Array, never, IrohTransportError>
  readonly close: Effect.Effect<void>
  /** Nonempty u32-BE frames. Serialize sends and finish once after the final frame. */
  readonly frames: (options?: { readonly maxFrameBytes?: number }) => {
    readonly receive: Effect.Effect<
      Option.Option<Uint8Array>,
      IrohTransportError | IrohProtocolError
    >
    readonly send: (
      payload: Uint8Array,
    ) => Effect.Effect<void, IrohTransportError | IrohProtocolError>
    readonly finish: Effect.Effect<void, IrohTransportError>
  }
  readonly messages: <S extends Schema.Constraint>(options: {
    readonly schema: S
    readonly maxFrameBytes?: number
  }) => {
    readonly read: Stream.Stream<
      S['Type'],
      IrohTransportError | IrohProtocolError,
      S['DecodingServices']
    >
    readonly write: Sink.Sink<
      void,
      S['Type'],
      never,
      IrohTransportError | IrohProtocolError,
      S['EncodingServices']
    >
  }
}

const makeBi = ({
  connection,
  bi,
}: {
  connection: Native.Connection
  bi: Native.BiStream
}): IrohBiStream => {
  const send = bi.send
  const recv = bi.recv
  const cancel = () => closeConnection(connection)
  let sendFinished = false
  let recvFinished = false
  let sendInFlight = 0
  let recvInFlight = 0
  const recvOperation = <A>({ operation, start }: { operation: string; start: () => Promise<A> }) =>
    nativeCall({
      operation,
      start: async () => {
        recvInFlight++
        try {
          return await start()
        } catch (cause) {
          recvFinished = true
          throw cause
        } finally {
          recvInFlight--
        }
      },
      cancel,
    })
  const sendOperation = <A>({ operation, start }: { operation: string; start: () => Promise<A> }) =>
    nativeCall({
      operation,
      start: async () => {
        sendInFlight++
        try {
          return await start()
        } catch (cause) {
          sendFinished = true
          throw cause
        } finally {
          sendInFlight--
        }
      },
      cancel,
    })
  const readChunk = (size: number) =>
    recvOperation({
      operation: 'read',
      start: async () => {
        const bytes = await recv.read(size)
        if (bytes.length === 0) recvFinished = true
        return bytes
      },
    })
  const exact = (size: number) =>
    recvOperation({ operation: 'readExact', start: () => recv.readExact(size) })
  const writeBytes = (bytes: Uint8Array) =>
    sendOperation({ operation: 'write', start: () => send.writeAll(Array.from(bytes)) })
  const finish = sendOperation({
    operation: 'finish',
    start: async () => {
      await send.finish()
      sendFinished = true
    },
  })
  const frames: IrohBiStream['frames'] = ({ maxFrameBytes = 1024 * 1024 } = {}) => {
    const protocolError = (message: string) =>
      new IrohProtocolError({ operation: 'frame', message, cause: undefined })
    const validLimit =
      Number.isSafeInteger(maxFrameBytes) && maxFrameBytes > 0 && maxFrameBytes <= 0xffffffff
    const validateLimit =
      validLimit === true
        ? Effect.void
        : Effect.fail(protocolError('maxFrameBytes must be a positive u32'))
    const checkSize = (size: number) =>
      size > 0 && size <= maxFrameBytes
        ? Effect.void
        : Effect.fail(
            protocolError(`Frame length ${size} exceeds limit ${maxFrameBytes} or is empty`),
          )
    return {
      receive: Effect.gen(function* () {
        yield* validateLimit
        const first = yield* readChunk(4)
        if (first.length === 0) return Option.none()
        const header = first.length === 4 ? first : first.concat(yield* exact(4 - first.length))
        const size = header[0]! * 0x1000000 + header[1]! * 0x10000 + header[2]! * 0x100 + header[3]!
        yield* checkSize(size)
        return Option.some(Uint8Array.from(yield* exact(size)))
      }),
      send: Effect.fn('Iroh.sendFrame')(function* (payload: Uint8Array) {
        yield* validateLimit
        yield* checkSize(payload.length)
        const header = new Uint8Array(4)
        new DataView(header.buffer).setUint32(0, payload.length, false)
        // Keep large route bodies out of an otherwise unnecessary header+payload copy.
        yield* writeBytes(header)
        yield* writeBytes(payload)
      }),
      finish,
    }
  }
  return {
    close: Effect.tryPromise({
      try: async () => {
        if (connection.closeReason() !== null) return
        if (sendInFlight > 0 || recvInFlight > 0) {
          sendFinished = true
          recvFinished = true
          cancel()
          return
        }
        const teardown: Promise<unknown>[] = []
        if (sendFinished === false) {
          sendFinished = true
          teardown.push(send.reset(0n).catch(() => {}))
        }
        if (recvFinished === false) {
          recvFinished = true
          teardown.push(recv.stop(0n).catch(() => {}))
        }
        await Promise.all(teardown)
      },
      catch: () => undefined,
    }).pipe(Effect.ignore),
    read: Stream.fromEffectRepeat(
      Effect.gen(function* () {
        const bytes = yield* readChunk(64 * 1024)
        if (bytes.length === 0) return yield* Cause.done()
        return Uint8Array.from(bytes)
      }),
    ),
    write: Sink.forEach(writeBytes).pipe(Sink.mapEffect(() => finish)),
    frames,
    messages: <S extends Schema.Constraint>({
      schema,
      maxFrameBytes = 1024 * 1024,
    }: {
      readonly schema: S
      readonly maxFrameBytes?: number
    }) => {
      const json = Schema.fromJsonString(schema)
      const decode = Schema.decodeUnknownEffect(json)
      const encode = Schema.encodeEffect(json)
      const framed = frames({ maxFrameBytes })
      const protocolError = ({
        operation,
        message,
        cause,
      }: {
        operation: string
        message: string
        cause: unknown
      }) => new IrohProtocolError({ operation, message, cause })
      const read = Stream.fromEffectRepeat(
        Effect.gen(function* () {
          const frame = yield* framed.receive
          if (Option.isNone(frame) === true) return yield* Cause.done()
          const text = yield* Effect.try({
            try: () => new TextDecoder('utf-8', { fatal: true }).decode(frame.value),
            catch: (cause) =>
              protocolError({ operation: 'decode', message: 'Frame is not valid UTF-8', cause }),
          })
          return yield* decode(text).pipe(
            Effect.mapError((cause) =>
              protocolError({
                operation: 'decode',
                message: 'Frame failed Schema decoding',
                cause,
              }),
            ),
          )
        }),
      )
      const write = Sink.forEach(
        Effect.fn('Iroh.encodeFrame')(function* (value: S['Type']) {
          const text = yield* encode(value).pipe(
            Effect.mapError((cause) =>
              protocolError({
                operation: 'encode',
                message: 'Message failed Schema encoding',
                cause,
              }),
            ),
          )
          yield* framed.send(encoder.encode(text))
        }),
      ).pipe(Sink.mapEffect(() => framed.finish))
      return { read, write }
    },
  }
}

/** A scoped authenticated connection. Bi-stream interruption closes this connection. */
export interface IrohConnection {
  readonly remoteId: string
  readonly alpn: string
  readonly openBi: Effect.Effect<IrohBiStream, IrohTransportError, Scope.Scope>
  readonly acceptBi: Effect.Effect<IrohBiStream, IrohTransportError, Scope.Scope>
  readonly paths: Effect.Effect<readonly Native.PathSnapshot[], IrohTransportError>
  readonly close: Effect.Effect<void>
}

const makeConnection = (connection: Native.Connection): IrohConnection => {
  const close = Effect.sync(() => closeConnection(connection))
  const acquireBi = (operation: 'openBi' | 'acceptBi') =>
    Effect.acquireRelease(
      nativeCall({
        operation,
        start: () => connection[operation](),
        cancel: () => closeConnection(connection),
      }).pipe(Effect.map((bi) => makeBi({ connection, bi }))),
      (bi) => bi.close,
      { interruptible: true },
    )
  return {
    remoteId: connection.remoteId().toString(),
    alpn: new TextDecoder().decode(Uint8Array.from(connection.alpn())),
    openBi: acquireBi('openBi'),
    acceptBi: acquireBi('acceptBi'),
    close,
    paths: Effect.try({
      try: () => connection.paths(),
      catch: (cause) => transportError({ operation: 'paths', cause }),
    }),
  }
}

/** Endpoint service: its Layer owns bind/close, callers own connection scopes. */
export class IrohEndpoint extends Context.Service<
  IrohEndpoint,
  {
    readonly address: Effect.Effect<NodeAddr, IrohTransportError>
    /** Raw 32-byte ed25519 public key authenticated by every connection. */
    readonly publicKey: Effect.Effect<Uint8Array, IrohTransportError>
    /** Official base32 EndpointTicket for the current address hints. */
    readonly ticket: Effect.Effect<string, IrohTransportError>
    readonly online: Effect.Effect<void, IrohTransportError>
    readonly connect: (options: {
      readonly addr: NodeAddr
      readonly alpn: string
    }) => Effect.Effect<IrohConnection, IrohTransportError, Scope.Scope>
    readonly accept: Effect.Effect<Option.Option<IrohConnection>, IrohTransportError, Scope.Scope>
    readonly close: Effect.Effect<void>
  }
>()('@overeng/effect-iroh/IrohEndpoint') {
  static readonly make = Effect.fn('Iroh.bind')(function* (options: EndpointOptions) {
    const native = yield* Effect.try({
      try: (): typeof Native => {
        const require = createRequire(import.meta.url)
        // oxlint-disable-next-line import/no-dynamic-require -- callers may select a rebuilt native binding.
        return require(options.nativeLibraryPath ?? '@number0/iroh')
      },
      catch: (cause) =>
        new IrohInitError({
          message: 'Unable to load the official iroh Node native binding',
          cause,
        }),
    })
    const endpoint = yield* Effect.acquireRelease(
      Effect.tryPromise({
        try: () => {
          const builder = native.Endpoint.builder()
          if (options.preset === 'minimal') builder.applyMinimal()
          else builder.applyN0()
          builder.alpns(options.alpns.map((alpn) => Array.from(encoder.encode(alpn))))
          if (options.bindAddr !== undefined) builder.bindAddr(options.bindAddr)
          if (options.secretKey !== undefined) builder.secretKey(Array.from(options.secretKey))
          return builder.bind()
        },
        catch: (cause) => new IrohInitError({ message: 'Unable to bind iroh endpoint', cause }),
      }),
      (boundEndpoint) => Effect.promise(() => boundEndpoint.close()),
    )
    const close = Effect.promise(() => endpoint.close())
    const own = (acquire: Effect.Effect<Native.Connection, IrohTransportError>) =>
      Effect.acquireRelease(
        acquire,
        (connection) => Effect.sync(() => closeConnection(connection)),
        { interruptible: true },
      ).pipe(Effect.map(makeConnection))
    const connect = Effect.fn('Iroh.connect')(function* ({
      addr: nodeAddr,
      alpn,
    }: {
      readonly addr: NodeAddr
      readonly alpn: string
    }) {
      const addr = yield* Effect.try({
        try: () =>
          new native.EndpointAddr(native.EndpointId.fromString(nodeAddr.id), nodeAddr.relayUrl, [
            ...nodeAddr.directAddresses,
          ]),
        catch: (cause) => transportError({ operation: 'address', cause }),
      })
      return yield* own(
        nativeCall({
          operation: 'connect',
          start: () => endpoint.connect(addr, Array.from(encoder.encode(alpn))),
          cancel: () => endpoint.close(),
          releaseLate: closeConnection,
        }),
      )
    })
    const accept = Effect.acquireRelease(
      nativeCall({
        operation: 'accept',
        start: async () => {
          const incoming = await endpoint.acceptNext()
          if (incoming === null) return undefined
          const accepting = await incoming.accept()
          return accepting.connect()
        },
        cancel: () => endpoint.close(),
        releaseLate: (connection) => {
          if (connection !== undefined) closeConnection(connection)
        },
      }),
      (connection) =>
        Effect.sync(() => {
          if (connection !== undefined) closeConnection(connection)
        }),
      { interruptible: true },
    ).pipe(
      Effect.map((connection) =>
        connection === undefined ? Option.none() : Option.some(makeConnection(connection)),
      ),
    )
    return {
      address: Effect.try({
        try: () => {
          const addr = endpoint.addr()
          const relayUrl = addr.relayUrl()
          return {
            id: addr.id().toString(),
            directAddresses: addr.directAddresses(),
            ...(relayUrl === null ? {} : { relayUrl }),
          }
        },
        catch: (cause) => transportError({ operation: 'address', cause }),
      }),
      publicKey: Effect.try({
        try: () => Uint8Array.from(endpoint.id().toBytes()),
        catch: (cause) => transportError({ operation: 'publicKey', cause }),
      }),
      ticket: Effect.try({
        try: () => native.EndpointTicket.fromAddr(endpoint.addr()).toString(),
        catch: (cause) => transportError({ operation: 'ticket', cause }),
      }),
      online: nativeCall({
        operation: 'online',
        start: () => endpoint.online(),
        cancel: () => endpoint.close(),
      }),
      connect,
      accept,
      close,
    }
  })

  static readonly layer = (options: EndpointOptions) => Layer.effect(this, this.make(options))
}
