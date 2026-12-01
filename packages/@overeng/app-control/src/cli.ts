#!/usr/bin/env node
import { copyFile, writeFile } from 'node:fs/promises'

import { startBroker } from './broker.ts'
import { brokerConnection, createClient } from './client.ts'
import { ControlError } from './protocol.ts'
export { failure } from './protocol.ts'

/** Formats bounded human-readable output; JSON mode remains untruncated. */
export const pretty = (value: unknown): string => {
  const text = JSON.stringify(
    value,
    (_key, item) =>
      typeof item === 'string' && item.length > 200
        ? `${item.slice(0, 197)}...`
        : Array.isArray(item) === true && item.length > 12
          ? [...item.slice(0, 12), `... ${item.length - 12} more`]
          : item,
    2,
  )
  const lines = text.split('\n')
  return lines.length > 60
    ? `${lines.slice(0, 59).join('\n')}\n... (${lines.length} lines; use --json)`
    : text
}
const selections = (text: string | undefined) =>
  text?.trimStart().startsWith('[') === true ? JSON.parse(text) : (text?.split(',') ?? [])

/** Runs the broker or dispatches a selected control operation. */
export const runCli = async (argv: string[]): Promise<void> => {
  const flags = new Map<string, string>()
  const args: string[] = []
  let json = false
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index]!
    if (arg === '--json') {
      json = true
      continue
    }
    if (arg === '--help' || arg === '-h') {
      console.log(
        'appctl [--app APP --instance ID --state PATH --json] ls|describe|query NAME [JSON]|invoke NAME [JSON]|snapshot name,name|wait QUERY POINTER OP [JSON]|idle|tasks|logs|screenshot|broker [--port PORT]\nOptions: --return-queries a,b --timeout MS --since SEQ --out PATH --input JSON (wait)',
      )
      return
    }
    if (arg.startsWith('--') === false) {
      args.push(arg)
      continue
    }
    const [key, inline] = arg.slice(2).split('=', 2)
    if (
      key === undefined ||
      key === '' ||
      [
        'app',
        'instance',
        'state',
        'port',
        'timeout',
        'return-queries',
        'since',
        'out',
        'input',
      ].includes(key) === false
    )
      throw new ControlError('Usage', `Unknown option ${arg}`)
    const value = inline ?? argv[++index]
    if (value === undefined || value.startsWith('--') === true)
      throw new ControlError('Usage', `Missing value for ${arg}`)
    flags.set(key, value)
  }
  const command = args[0]
  if (command === 'broker') {
    const service = await startBroker({
      port: Number(flags.get('port') ?? 15700),
      stateFile: flags.get('state'),
    })
    console.error(`appctl broker 127.0.0.1:${service.port}`)
    const stop = Promise.withResolvers<void>()
    const signal = () => stop.resolve()
    process.once('SIGINT', signal)
    process.once('SIGTERM', signal)
    try {
      await stop.promise
    } finally {
      process.off('SIGINT', signal)
      process.off('SIGTERM', signal)
      await service.dispose()
    }
    return
  }
  const client = createClient(
    await brokerConnection({
      stateFile: flags.get('state'),
      app: flags.get('app'),
      instance: flags.get('instance'),
    }),
  )
  try {
    const returnQueries = selections(flags.get('return-queries'))
    let output: unknown
    switch (command) {
      case 'ls':
        output = await client.call('broker.ls')
        break
      case 'describe':
        output = await client.describe()
        break
      case 'snapshot':
        if (args[1] === undefined || args[1] === '')
          throw new ControlError('Usage', 'snapshot requires query names separated by commas')
        output = await client.call('app.snapshot', { queries: selections(args[1]) })
        break
      case 'query':
      case 'invoke':
        if (args[1] === undefined || args[1] === '')
          throw new ControlError('Usage', 'Operation name required')
        output = await client.call(`app.${command}`, {
          name: args[1],
          input: args[2] !== undefined && args[2] !== '' ? JSON.parse(args[2]) : {},
          ...(command === 'invoke' ? { returnQueries } : {}),
        })
        break
      case 'idle':
        output = await client.call('app.idle', {
          returnQueries,
          timeoutMs: Number(flags.get('timeout') ?? 5000),
        })
        break
      case 'tasks':
        output = await client.call('app.tasks')
        break
      case 'wait':
        if (args.length < 4)
          throw new ControlError(
            'Usage',
            'wait QUERY POINTER equals|gte|lte|contains|exists [JSON]',
          )
        output = await client.call('app.wait', {
          query: args[1],
          input: flags.has('input') === true ? JSON.parse(flags.get('input')!) : {},
          predicate: {
            pointer: args[2],
            op: args[3],
            ...(args[4] === undefined ? {} : { value: JSON.parse(args[4]) }),
          },
          timeoutMs: Number(flags.get('timeout') ?? 5000),
        })
        break
      case 'logs':
        output = await client.call('app.logs', { since: Number(flags.get('since') ?? 0) })
        break
      case 'screenshot':
        output = await client.call('app.screenshot')
        if (flags.has('out') === true && output !== null && typeof output === 'object') {
          if ('base64' in output && typeof output.base64 === 'string')
            await writeFile(flags.get('out')!, Buffer.from(output.base64, 'base64'))
          else if ('path' in output && typeof output.path === 'string')
            await copyFile(output.path, flags.get('out')!)
          output = { path: flags.get('out') }
        }
        break
      default:
        throw new ControlError('Usage', 'Use --help')
    }
    console.log(json === true ? JSON.stringify(output) : pretty(output))
  } finally {
    await client.dispose()
  }
}
