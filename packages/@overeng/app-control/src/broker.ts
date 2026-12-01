import { randomUUID } from 'node:crypto'
import { mkdir, unlink, readFile, writeFile, rename } from 'node:fs/promises'
import { createServer } from 'node:http'
import type { Socket } from 'node:net'
import { dirname } from 'node:path'

import { statePath, validateStateDirectory } from './native.ts'
import {
  ControlError,
  Discovery,
  Registration,
  RpcResponse,
  decode,
  failure,
  parseRequest,
  type Instance,
  type Request,
  type Response as RpcReply,
} from './protocol.ts'
import { NodeWebSocket, acceptWebSocket } from './transports/node-websocket.ts'

interface SocketData {
  instance?: Instance
  client?: boolean
  app?: string
  selectedInstance?: string
}
interface Pending {
  socket: NodeWebSocket<SocketData>
  resolve(value: RpcReply): void
  timer: NodeJS.Timeout
}
export { statePath } from './native.ts'
/** Starts the authenticated local broker and owns all accepted connections. */
export const startBroker = async (
  options: { port?: number; token?: string; stateFile?: string | false | undefined } = {},
) => {
  const path = options.stateFile === false ? undefined : (options.stateFile ?? statePath())
  const token = options.token ?? randomUUID()
  const instances = new Map<string, { socket: NodeWebSocket<SocketData>; instance: Instance }>()
  const pending = new Map<string, Pending>()
  let sequence = 0
  const clients = new Set<NodeWebSocket<SocketData>>()
  const descriptions = new Map<string, unknown>()
  const route = async ({
    request,
    selection,
  }: {
    request: Request
    selection: { app?: string | undefined; instance?: string | undefined }
  }): Promise<RpcReply> => {
    if (request.method === 'broker.ls')
      return {
        jsonrpc: '2.0',
        id: request.id,
        result: [...instances.values()].map(({ instance }) => instance),
      }
    const candidates = [...instances.values()].filter(
      ({ instance }) =>
        (selection.app === undefined || selection.app === '' || instance.app === selection.app) &&
        (selection.instance === undefined ||
          selection.instance === '' ||
          instance.instanceId === selection.instance),
    )
    if (candidates.length !== 1)
      throw new ControlError(
        candidates.length > 0 ? 'AmbiguousInstance' : 'InstanceNotFound',
        candidates.length > 0 ? 'Select --app and/or --instance' : 'No matching connected app',
      )
    if (pending.size >= 256) throw new ControlError('Busy', 'Broker has 256 pending requests')
    const target = candidates[0]!
    const cacheKey = JSON.stringify([
      target.instance.app,
      target.instance.build.machineVersion,
      target.instance.platform,
      target.instance.protocolVersion,
    ])
    if (request.method === 'app.describe' && descriptions.has(cacheKey) === true)
      return { jsonrpc: '2.0', id: request.id, result: descriptions.get(cacheKey) }
    const id = `broker-${++sequence}`
    const deferred = Promise.withResolvers<RpcReply>()
    const wait =
      ['app.wait', 'app.idle'].includes(request.method) === true &&
      typeof request.params === 'object' &&
      request.params !== null &&
      'timeoutMs' in request.params &&
      typeof request.params.timeoutMs === 'number'
        ? Math.min(300000, request.params.timeoutMs)
        : 30000
    const timer = setTimeout(() => {
      pending.delete(id)
      deferred.resolve(failure(request.id, new ControlError('Timeout', 'App did not respond')))
    }, wait + 1000)
    pending.set(id, {
      socket: target.socket,
      resolve: (response) => {
        if (request.method === 'app.describe' && 'result' in response)
          descriptions.set(cacheKey, response.result)
        deferred.resolve({ ...response, id: request.id })
      },
      timer,
    })
    target.socket.send(JSON.stringify({ ...request, id }))
    return deferred.promise
  }
  const sockets = new Set<NodeWebSocket<SocketData>>()
  const connections = new Set<Socket>()
  let stopping = false
  const server = createServer(async (request, response) => {
    const json = ({ value, status = 200 }: { value: unknown; status?: number }) => {
      if (response.destroyed === true) return
      response.writeHead(status, { 'content-type': 'application/json' })
      response.end(JSON.stringify(value))
    }
    let url: URL
    try {
      url = new URL(request.url ?? '/', 'http://127.0.0.1')
    } catch {
      response.writeHead(400).end('Invalid URL')
      return
    }
    if (request.headers.authorization !== `Bearer ${token}`) {
      request.resume()
      json({
        value: failure(null, new ControlError('Unauthorized', 'Broker token required')),
        status: 401,
      })
      return
    }
    if (url.pathname !== '/rpc' || request.method !== 'POST') {
      request.resume()
      response.writeHead(404).end('Not found')
      return
    }
    let rpc: Request | undefined
    try {
      const chunks: Buffer[] = []
      let bytes = 0
      for await (const chunk of request.iterator({ destroyOnReturn: false })) {
        const buffer = Buffer.isBuffer(chunk) === true ? chunk : Buffer.from(chunk)
        bytes += buffer.length
        if (bytes > 1024 * 1024) {
          response.writeHead(413, { connection: 'close' }).end('Request too large')
          request.resume()
          return
        }
        chunks.push(buffer)
      }
      rpc = parseRequest(Buffer.concat(chunks, bytes).toString('utf8'))
      json({
        value: await route({
          request: rpc,
          selection: {
            app: url.searchParams.get('app') ?? undefined,
            instance: url.searchParams.get('instance') ?? undefined,
          },
        }),
      })
    } catch (error) {
      json({ value: failure(rpc?.id ?? null, error) })
    }
  })
  server.on('connection', (socket) => {
    connections.add(socket)
    socket.once('close', () => connections.delete(socket))
  })
  server.on('upgrade', (upgradeRequest, connection, head) => {
    let url: URL
    try {
      url = new URL(upgradeRequest.url ?? '/', 'http://127.0.0.1')
    } catch {
      connection.end('HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n')
      return
    }
    const isClient = url.pathname === '/clients'
    if (
      stopping === true ||
      (isClient === true ? url.searchParams.get('token') !== token : url.pathname !== '/apps') ===
        true
    ) {
      connection.end('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n')
      return
    }
    if (acceptWebSocket(upgradeRequest, connection) === false) {
      connection.end('HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n')
      return
    }
    const data: SocketData =
      isClient === true
        ? {
            client: true,
            ...(url.searchParams.has('app') === true ? { app: url.searchParams.get('app')! } : {}),
            ...(url.searchParams.has('instance') === true
              ? { selectedInstance: url.searchParams.get('instance')! }
              : {}),
          }
        : {}
    let registrationTimer: NodeJS.Timeout | undefined
    const ownerSocket = new NodeWebSocket(
      connection,
      data,
      (socket, message) => {
        try {
          if (socket.data.client === true) {
            const request = parseRequest(String(message))
            void route({
              request,
              selection: {
                app: socket.data.app,
                instance: socket.data.selectedInstance,
              },
            }).then(
              (response) => {
                if (socket.readyState === 1) socket.send(JSON.stringify(response))
              },
              (error) => {
                if (socket.readyState === 1) socket.send(JSON.stringify(failure(request.id, error)))
              },
            )
            return
          }
          const incoming = JSON.parse(String(message))
          if (
            socket.data.instance !== undefined &&
            incoming.jsonrpc === '2.0' &&
            incoming.method === 'app.notification' &&
            !('id' in incoming)
          ) {
            for (const client of clients)
              if (
                (client.data.app === undefined ||
                  client.data.app === '' ||
                  client.data.app === socket.data.instance.app) &&
                (client.data.selectedInstance === undefined ||
                  client.data.selectedInstance === '' ||
                  client.data.selectedInstance === socket.data.instance.instanceId)
              )
                client.send(
                  JSON.stringify({
                    ...incoming,
                    params: { ...incoming.params, instanceId: socket.data.instance.instanceId },
                  }),
                )
            return
          }
          if (socket.data.instance === undefined) {
            const request = parseRequest(String(message))
            if (request.method !== 'broker.register')
              throw new ControlError('Unauthorized', 'Register first')
            if (
              request.params === null ||
              typeof request.params !== 'object' ||
              !('token' in request.params) ||
              request.params.token !== token
            )
              throw new ControlError('Unauthorized', 'Invalid broker token')
            const instance = decode(Registration, request.params)
            if (instances.has(instance.instanceId) === true)
              throw new ControlError('DuplicateInstance', instance.instanceId)
            socket.data.instance = instance
            instances.set(instance.instanceId, { socket, instance })
            clearTimeout(registrationTimer)
            socket.send(
              JSON.stringify({ jsonrpc: '2.0', id: request.id, result: { registered: true } }),
            )
          } else {
            const response = decode(RpcResponse, JSON.parse(String(message)))
            const entry = pending.get(String(response.id))
            if (entry?.socket === socket) {
              clearTimeout(entry.timer)
              pending.delete(String(response.id))
              entry.resolve(response)
            }
          }
        } catch (error) {
          socket.send(JSON.stringify(failure(null, error)))
          if (socket.data.instance === undefined && socket.data.client !== true)
            socket.close(1008, 'Registration rejected')
        }
      },
      (socket) => {
        clearTimeout(registrationTimer)
        sockets.delete(socket)
        clients.delete(socket)
        if (socket.data.instance !== undefined) instances.delete(socket.data.instance.instanceId)
        for (const [id, entry] of pending)
          if (entry.socket === socket) {
            clearTimeout(entry.timer)
            pending.delete(id)
            entry.resolve(failure(id, new ControlError('InstanceDisconnected', 'App disconnected')))
          }
      },
    )
    sockets.add(ownerSocket)
    if (isClient === true) clients.add(ownerSocket)
    else {
      registrationTimer = setTimeout(() => ownerSocket.close(1008, 'Registration timeout'), 5000)
      registrationTimer.unref()
    }
    if (head.length > 0) ownerSocket.receive(head)
  })
  const listening = Promise.withResolvers<void>()
  server.once('error', listening.reject)
  server.listen(options.port ?? 0, '127.0.0.1', () => {
    server.off('error', listening.reject)
    listening.resolve()
  })
  await listening.promise
  const address = server.address()
  if (address === null || typeof address === 'string')
    throw new ControlError('BrokerUnavailable', 'Broker did not bind a TCP port')
  const discovery = { port: address.port, token }
  const stop = async () => {
    stopping = true
    const closed = Promise.withResolvers<void>()
    server.close((error) => (error !== undefined ? closed.reject(error) : closed.resolve()))
    for (const socket of sockets) socket.terminate()
    for (const socket of connections) socket.destroy()
    await closed.promise
  }
  if (path !== undefined && path !== '') {
    const temporary = `${path}.${randomUUID()}`
    try {
      await mkdir(dirname(path), { recursive: true, mode: 0o700 })
      if (options.stateFile === undefined) await validateStateDirectory(path)
      await writeFile(temporary, JSON.stringify(discovery), { mode: 0o600, flag: 'wx' })
      await rename(temporary, path)
    } catch (error) {
      await stop()
      await unlink(temporary).catch(() => undefined)
      throw error
    }
  }
  let disposal: Promise<void> | undefined
  return {
    ...discovery,
    dispose() {
      return (disposal ??= (async () => {
        for (const [id, entry] of pending) {
          clearTimeout(entry.timer)
          entry.resolve(failure(id, new ControlError('BrokerStopped', 'Broker stopped')))
        }
        pending.clear()
        for (const socket of sockets) socket.close(1001, 'Broker shutting down')
        await stop()
        if (path !== undefined && path !== '') {
          try {
            const current = decode(Discovery, JSON.parse(await readFile(path, 'utf8')))
            if (current.token === token) await unlink(path)
          } catch (error) {
            if (
              (error !== null &&
                typeof error === 'object' &&
                'code' in error &&
                error.code === 'ENOENT') === false
            )
              throw error
          }
        }
      })())
    },
  }
}
