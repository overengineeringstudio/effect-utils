import { createHash } from 'node:crypto'
import type { IncomingMessage } from 'node:http'
import type { Duplex } from 'node:stream'

const MAX_MESSAGE = 8 * 1024 * 1024
const MAX_BUFFERED = 16 * 1024 * 1024
const utf8 = new TextDecoder('utf-8', { fatal: true })
const validCloseCode = (code: number): boolean =>
  (code >= 1000 && code <= 1014 && ![1004, 1005, 1006].includes(code)) ||
  (code >= 3000 && code <= 4999)

/** Server-only RFC 6455 transport. No extensions or subprotocols are negotiated. */
export class NodeWebSocket<TData> {
  readyState = 1
  private header = Buffer.alloc(14)
  private headerBytes = 0
  private headerLength = 2
  private message: Buffer = Buffer.alloc(0)
  private payload: Buffer | undefined
  private final = false
  private payloadBytes = 0
  private opcode = 0
  private closeTimer: NodeJS.Timeout | undefined
  private finished = false
  private fragmentOpcode = 0
  private readonly socket: Duplex
  readonly data: TData
  private readonly onMessage: (socket: NodeWebSocket<TData>, message: string) => void
  private readonly onClose: (socket: NodeWebSocket<TData>) => void
  private messageBytes = 0
  // eslint-disable-next-line overeng/named-args -- Preserve the exported transport constructor contract.
  constructor(
    socket: Duplex,
    data: TData,
    onMessage: (socket: NodeWebSocket<TData>, message: string) => void,
    onClose: (socket: NodeWebSocket<TData>) => void,
  ) {
    this.socket = socket
    this.data = data
    this.onMessage = onMessage
    this.onClose = onClose
    socket.on('data', (chunk: Buffer) => this.receive(chunk))
    socket.on('error', () => this.terminate())
    socket.on('end', () => this.terminate())
    socket.on('close', () => this.finish())
  }

  send(message: string): void {
    if (this.readyState !== 1) return
    const bytes = Buffer.byteLength(message)
    if (bytes > MAX_MESSAGE) {
      this.close(1009, 'Message too large')
      return
    }
    this.frame({ opcode: 1, payload: Buffer.from(message) })
  }

  // eslint-disable-next-line overeng/named-args -- Match the standard WebSocket close(code, reason) API.
  close(code = 1000, reason = ''): void {
    if (this.readyState !== 1) return
    const reasonBytes = Buffer.from(reason)
    const payload = Buffer.alloc(2 + Math.min(reasonBytes.length, 123))
    payload.writeUInt16BE(code)
    reasonBytes.copy(payload, 2, 0, payload.length - 2)
    this.readyState = 2
    this.frame({ opcode: 8, payload })
    this.closeTimer = setTimeout(() => this.terminate(), 1000)
    this.closeTimer.unref()
  }

  terminate(): void {
    this.socket.destroy()
    this.finish()
  }
  private finish(): void {
    if (this.finished === true) return
    this.finished = true
    this.readyState = 3
    clearTimeout(this.closeTimer)
    this.message = Buffer.alloc(0)
    this.payload = undefined
    this.onClose(this)
  }

  private frame({ opcode, payload }: { opcode: number; payload: Buffer }): void {
    if (this.socket.destroyed === true) return
    const headerLength = payload.length < 126 ? 2 : payload.length <= 65535 ? 4 : 10
    if (this.socket.writableLength + headerLength + payload.length > MAX_BUFFERED) {
      this.terminate()
      return
    }
    const frame = Buffer.allocUnsafe(headerLength + payload.length)
    frame[0] = 0x80 | opcode
    frame[1] = headerLength === 2 ? payload.length : headerLength === 4 ? 126 : 127
    if (headerLength === 4) frame.writeUInt16BE(payload.length, 2)
    if (headerLength === 10) frame.writeBigUInt64BE(BigInt(payload.length), 2)
    payload.copy(frame, headerLength)
    this.socket.write(frame)
  }

  /** Includes bytes delivered with the HTTP upgrade, before the next data event. */
  receive(chunk: Buffer): void {
    let offset = 0
    while (offset < chunk.length && this.readyState !== 3) {
      if (this.payload === undefined) {
        const count = Math.min(this.headerLength - this.headerBytes, chunk.length - offset)
        chunk.copy(this.header, this.headerBytes, offset, offset + count)
        this.headerBytes += count
        offset += count
        if (this.headerBytes < this.headerLength) continue
        if (this.headerLength === 2) {
          const first = this.header[0]!,
            second = this.header[1]!
          this.opcode = first & 15
          this.final = (first & 128) !== 0
          const size = second & 127
          if (
            (first & 112) !== 0 ||
            (second & 128) === 0 ||
            [0, 1, 2, 8, 9, 10].includes(this.opcode) === false ||
            (this.opcode >= 8 && (this.final === false || size > 125))
          ) {
            this.close(1002, 'Invalid frame')
            return
          }
          if (this.opcode < 8 && (this.opcode === 0) !== (this.fragmentOpcode !== 0)) {
            this.close(1002, 'Invalid continuation')
            return
          }
          this.headerLength = 6 + (size === 126 ? 2 : size === 127 ? 8 : 0)
          continue
        }
        const size = this.header[1]! & 127
        const length =
          size === 126
            ? this.header.readUInt16BE(2)
            : size === 127
              ? this.header.readBigUInt64BE(2)
              : size
        if (
          (size === 126 && length < 126) ||
          (size === 127 && (length < 65536 || (this.header[2]! & 128) !== 0))
        ) {
          this.close(1002, 'Invalid length')
          return
        }
        if (
          length > MAX_MESSAGE ||
          (this.opcode < 8 && BigInt(this.messageBytes) + BigInt(length) > BigInt(MAX_MESSAGE))
        ) {
          this.close(1009, 'Message too large')
          return
        }
        this.payload = Buffer.allocUnsafe(Number(length))
        this.payloadBytes = 0
      }
      const count = Math.min(this.payload.length - this.payloadBytes, chunk.length - offset)
      for (let index = 0; index < count; index++)
        this.payload[this.payloadBytes + index] =
          chunk[offset + index]! ^
          this.header[this.headerLength - 4 + ((this.payloadBytes + index) & 3)]!
      this.payloadBytes += count
      offset += count
      if (this.payloadBytes !== this.payload.length) continue
      const payload = this.payload
      this.payload = undefined
      this.headerBytes = 0
      this.headerLength = 2
      this.deliver(payload)
      if (this.readyState !== 1) return
    }
  }

  private deliver(payload: Buffer): void {
    if (this.opcode === 8) {
      if (payload.length === 1) {
        this.close(1002, 'Invalid close')
        return
      }
      if (payload.length >= 2) {
        if (validCloseCode(payload.readUInt16BE(0)) === false) {
          this.close(1002, 'Invalid close code')
          return
        }
        try {
          utf8.decode(payload.subarray(2))
        } catch {
          this.close(1007, 'Invalid UTF-8')
          return
        }
      }
      if (this.readyState === 1) {
        this.readyState = 2
        this.frame({ opcode: 8, payload })
      }
      this.socket.end()
      this.closeTimer ??= setTimeout(() => this.terminate(), 1000)
      this.closeTimer.unref()
      return
    }
    if (this.readyState !== 1) return
    if (this.opcode === 9) {
      this.frame({ opcode: 10, payload })
      return
    }
    if (this.opcode === 10) return
    if (this.opcode !== 0) this.fragmentOpcode = this.opcode
    let message = payload
    if (this.final === false || this.opcode === 0) {
      const required = this.messageBytes + payload.length
      if (required > this.message.length) {
        const expanded = Buffer.allocUnsafe(
          Math.min(MAX_MESSAGE, Math.max(required, this.message.length * 2, 1024)),
        )
        this.message.copy(expanded, 0, 0, this.messageBytes)
        this.message = expanded
      }
      payload.copy(this.message, this.messageBytes)
      this.messageBytes = required
      if (this.final === false) return
      message = this.message.subarray(0, this.messageBytes)
    }
    const opcode = this.fragmentOpcode
    this.message = Buffer.alloc(0)
    this.fragmentOpcode = 0
    this.messageBytes = 0
    let text: string
    try {
      text = opcode === 1 ? utf8.decode(message) : message.toString('utf8')
    } catch {
      this.close(1007, 'Invalid UTF-8')
      return
    }
    this.onMessage(this, text)
  }
}

/** Validates an HTTP upgrade and writes the RFC 6455 handshake response. */
// eslint-disable-next-line overeng/named-args -- Preserve the exported HTTP upgrade adapter contract.
export const acceptWebSocket = (request: IncomingMessage, socket: Duplex): boolean => {
  const key = request.headers['sec-websocket-key']
  if (
    request.method !== 'GET' ||
    request.headers.upgrade?.toLowerCase() !== 'websocket' ||
    request.headers.connection
      ?.split(',')
      .some((value) => value.trim().toLowerCase() === 'upgrade') !== true ||
    request.headers['sec-websocket-version'] !== '13' ||
    typeof key !== 'string' ||
    /^[A-Za-z0-9+/]{22}==$/.test(key) === false ||
    Buffer.from(key, 'base64').length !== 16
  )
    return false
  const accept = createHash('sha1')
    .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest('base64')
  socket.write(
    `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
  )
  return true
}
