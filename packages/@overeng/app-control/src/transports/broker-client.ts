import { Schema } from 'effect'

import {
  ControlError,
  Registration,
  decode,
  parseRequest,
  result,
  failure,
  type Instance,
  type Request,
} from '../protocol.ts'
import type { Control, Transport } from '../registry.ts'

/** Broker endpoint, owner identity, and registration deadline settings. */
export interface BrokerOptions {
  port: number
  token: string
  instanceId?: string
  platform?: string
  timeoutMs?: number
  uiAttach?: { endpoint: string; targetId: string } | undefined
}
/** Exposes an owner registry over the broker's WebSocket channel. */
export const broker = (options: BrokerOptions): Transport => ({
  async expose(control: Control) {
    const socket = new WebSocket(`ws://127.0.0.1:${options.port}/apps`)
    const ready = Promise.withResolvers<void>()
    const closed = Promise.withResolvers<void>()
    let registered = false
    const timeout = setTimeout(() => {
      ready.reject(new ControlError('Timeout', 'Broker registration timed out'))
      socket.close()
    }, options.timeoutMs ?? 10000)
    const subscriptions = new Map<string, () => void>()
    const instance: Instance = decode(Registration, {
      ...control.identity,
      instanceId: options.instanceId ?? crypto.randomUUID(),
      platform: options.platform ?? 'bun-headless',
      protocolVersion: 3,
      ...(options.uiAttach !== undefined ? { uiAttach: options.uiAttach } : {}),
    })
    socket.addEventListener('open', () =>
      socket.send(
        JSON.stringify({
          jsonrpc: '2.0',
          id: 'register',
          method: 'broker.register',
          params: { token: options.token, ...instance },
        }),
      ),
    )
    socket.addEventListener('message', async (event) => {
      let request: Request | undefined
      try {
        if (registered === false) {
          result(JSON.parse(String(event.data)))
          registered = true
          clearTimeout(timeout)
          ready.resolve()
          return
        }
        request = parseRequest(String(event.data))
        if (request.method === 'app.subscribe') {
          const params = decode(
            Schema.Struct({ query: Schema.String, input: Schema.optional(Schema.Unknown) }),
            request.params,
          )
          const query = params.query
          const subscriptionId = crypto.randomUUID()
          let chain = Promise.resolve(),
            armed = false,
            dirty = false
          const notify = () => {
            if (armed === false) {
              dirty = true
              return
            }
            chain = chain
              .then(async () => {
                const value = await control.call('app.query', {
                  name: query,
                  input: params.input === undefined ? {} : params.input,
                })
                if (
                  subscriptions.has(subscriptionId) === true &&
                  socket.readyState === WebSocket.OPEN
                )
                  socket.send(
                    JSON.stringify({
                      jsonrpc: '2.0',
                      method: 'app.notification',
                      params: { subscriptionId, query, ...(value as object) },
                    }),
                  )
              })
              .catch(() => undefined)
          }
          subscriptions.set(subscriptionId, control.subscribe(notify))
          try {
            const initial = await control.call('app.query', {
              name: query,
              input: params.input === undefined ? {} : params.input,
            })
            socket.send(
              JSON.stringify({
                jsonrpc: '2.0',
                id: request.id,
                result: { subscriptionId, ...(initial as object) },
              }),
            )
            armed = true
            if (dirty !== false) notify()
          } catch (error) {
            subscriptions.get(subscriptionId)?.()
            subscriptions.delete(subscriptionId)
            throw error
          }
        } else if (request.method === 'app.unsubscribe') {
          const { subscriptionId } = decode(
            Schema.Struct({ subscriptionId: Schema.String }),
            request.params,
          )
          subscriptions.get(subscriptionId)?.()
          subscriptions.delete(subscriptionId)
          socket.send(JSON.stringify({ jsonrpc: '2.0', id: request.id, result: {} }))
        } else {
          const response = await control.handle(request)
          if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(response))
        }
      } catch (error) {
        if (registered === false) {
          clearTimeout(timeout)
          ready.reject(error)
          socket.close()
        } else if (socket.readyState === WebSocket.OPEN)
          socket.send(JSON.stringify(failure(request?.id ?? null, error)))
      }
    })
    socket.addEventListener('error', () => {
      if (registered === false) {
        clearTimeout(timeout)
        ready.reject(new ControlError('BrokerUnavailable', 'WebSocket connection failed'))
      }
    })
    socket.addEventListener('close', () => {
      for (const unsubscribe of subscriptions.values()) unsubscribe()
      subscriptions.clear()
      closed.resolve()
      clearTimeout(timeout)
      if (registered === false)
        ready.reject(new ControlError('BrokerDisconnected', 'Broker closed during registration'))
    })
    await ready.promise
    return {
      instanceId: instance.instanceId,
      dispose: async () => {
        socket.close()
        await closed.promise
      },
    }
  },
})
/** Connects an existing control registry and returns its transport lifetime. */
// eslint-disable-next-line overeng/named-args -- Preserve the public control-plus-options adapter contract.
export const connectBroker = (control: Control, options: BrokerOptions) =>
  broker(options).expose(control)
