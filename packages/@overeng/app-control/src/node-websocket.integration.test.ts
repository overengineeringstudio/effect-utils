import assert from 'node:assert/strict'
import { once } from 'node:events'
import { connect, type Socket } from 'node:net'

import { test } from 'vitest'

import { startBroker } from './broker.ts'

interface WireClient {
  socket: Socket
  frame(): Promise<{ opcode: number; payload: Buffer }>
}

const clientFrame = (opcode: number, payload: Buffer, final = true, masked = true): Buffer => {
  const extended = payload.length < 126 ? 0 : payload.length <= 65535 ? 2 : 8
  const header = Buffer.alloc(2 + extended + (masked === true ? 4 : 0))
  header[0] = (final === true ? 128 : 0) | opcode
  header[1] =
    (masked === true ? 128 : 0) | (extended === 0 ? payload.length : extended === 2 ? 126 : 127)
  if (extended === 2) header.writeUInt16BE(payload.length, 2)
  if (extended === 8) header.writeBigUInt64BE(BigInt(payload.length), 2)
  const mask = Buffer.from([1, 2, 3, 4])
  if (masked === true) mask.copy(header, 2 + extended)
  const body = Buffer.from(payload)
  if (masked === true)
    for (let index = 0; index < body.length; index++) body[index] = body[index]! ^ mask[index & 3]!
  return Buffer.concat([header, body])
}

const openClient = async (port: number, token: string, initial: Buffer = Buffer.alloc(0)) => {
  const socket = connect(port, '127.0.0.1')
  await once(socket, 'connect')
  const iterator = socket[Symbol.asyncIterator]()
  let buffered: Buffer = Buffer.alloc(0)
  const read = async (length: number): Promise<Buffer> => {
    while (buffered.length < length) {
      const next = await iterator.next()
      assert.equal(next.done, false, 'socket ended before expected bytes')
      buffered = Buffer.concat([buffered, Buffer.from(next.value)])
    }
    const result = buffered.subarray(0, length)
    buffered = buffered.subarray(length)
    return result
  }
  socket.write(
    Buffer.concat([
      Buffer.from(
        `GET /clients?token=${token} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n`,
      ),
      initial,
    ]),
  )
  let headers = ''
  while (headers.endsWith('\r\n\r\n') === false) headers += (await read(1)).toString()
  assert.match(headers, /^HTTP\/1.1 101 /)
  const frame = async () => {
    const header = await read(2)
    assert.equal(header[1]! & 128, 0, 'server frames must not be masked')
    const size = header[1]! & 127
    const length =
      size === 126
        ? (await read(2)).readUInt16BE()
        : size === 127
          ? Number((await read(8)).readBigUInt64BE())
          : size
    return { opcode: header[0]! & 15, payload: await read(length) }
  }
  return { socket, frame }
}

test(
  'Node broker accepts fragmented masked RPC with interleaved ping and upgrade head bytes',
  { timeout: 5000 },
  async () => {
    const broker = await startBroker({ stateFile: false })
    let client: WireClient | undefined
    try {
      const request = Buffer.from(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'broker.ls' }))
      client = await openClient(
        broker.port,
        broker.token,
        clientFrame(1, request.subarray(0, 7), false),
      )
      const ping = clientFrame(9, Buffer.from('ping'))
      // Deliberately split a frame header and mask across TCP writes.
      client.socket.write(ping.subarray(0, 1))
      client.socket.write(Buffer.concat([ping.subarray(1), clientFrame(0, request.subarray(7))]))
      const pong = await client.frame()
      assert.equal(pong.opcode, 10)
      assert.equal(pong.payload.toString(), 'ping')
      const response = await client.frame()
      assert.deepEqual(JSON.parse(response.payload.toString()), {
        jsonrpc: '2.0',
        id: 1,
        result: [],
      })
      const closing = Buffer.from([3, 232])
      client.socket.write(clientFrame(8, closing))
      assert.deepEqual(await client.frame(), { opcode: 8, payload: closing })
    } finally {
      client?.socket.destroy()
      await broker.dispose()
    }
  },
)

test(
  'Node broker rejects unmasked, invalid continuation, malformed UTF-8 and oversized frames',
  { timeout: 5000 },
  async () => {
    const broker = await startBroker({ stateFile: false })
    try {
      const oversized = Buffer.alloc(14)
      oversized[0] = 129
      oversized[1] = 255
      oversized.writeBigUInt64BE(BigInt(8 * 1024 * 1024 + 1), 2)
      for (const [frame, code] of [
        [clientFrame(1, Buffer.from('{}'), true, false), 1002],
        [clientFrame(0, Buffer.from('{}')), 1002],
        [clientFrame(1, Buffer.from([0xc3, 0x28])), 1007],
        [oversized, 1009],
        [clientFrame(8, Buffer.from([0])), 1002],
        [clientFrame(9, Buffer.from('ping'), false), 1002],
      ] as const) {
        const client = await openClient(broker.port, broker.token)
        try {
          client.socket.write(frame)
          const closed = await client.frame()
          assert.equal(closed.opcode, 8)
          assert.equal(closed.payload.readUInt16BE(), code)
        } finally {
          client.socket.destroy()
        }
      }
    } finally {
      await broker.dispose()
    }
  },
)

test(
  'Node broker preserves HTTP authorization and bounded request bodies',
  { timeout: 5000 },
  async () => {
    const broker = await startBroker({ stateFile: false })
    try {
      const url = `http://127.0.0.1:${broker.port}/rpc`
      assert.equal((await fetch(url, { method: 'POST', body: '{}' })).status, 401)
      const headers = { authorization: `Bearer ${broker.token}` }
      const response = await fetch(url, {
        method: 'POST',
        headers,
        body: JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'broker.ls' }),
      })
      assert.deepEqual(await response.json(), { jsonrpc: '2.0', id: 2, result: [] })
      assert.equal(
        (await fetch(url, { method: 'POST', headers, body: 'x'.repeat(1024 * 1024 + 1) })).status,
        413,
      )
    } finally {
      await broker.dispose()
      await broker.dispose()
    }
  },
)
