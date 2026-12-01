import { test } from 'bun:test'
import { mkdir, mkdtemp, rm } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'

import { startBroker } from './peer/src/broker.ts'
import { brokerConnection } from './peer/src/client.ts'
import { ControlError, result } from './peer/src/protocol.ts'
import { runConformance, SUITE_VERSION } from './suite.ts'

test(`Swift Inbox through the TS broker: ${SUITE_VERSION}`, async () => {
  const scratch = fileURLToPath(new URL('../tmp/', import.meta.url))
  await mkdir(scratch, { recursive: true })
  const directory = await mkdtemp(`${scratch}conformance-`)
  const stateFile = `${directory}/broker.json`
  const broker = await startBroker({ stateFile })
  const instance = `swift-conformance-${crypto.randomUUID()}`
  const executable = process.env.APPCTL_INBOX_EXECUTABLE ?? fileURLToPath(new URL('../Examples/Inbox/.build/debug/InboxHeadless', import.meta.url))
  const child = Bun.spawn([executable], {
    env: { ...process.env, APPCTL_STATE: stateFile, APPCTL_INSTANCE: instance },
    stdout: 'inherit', stderr: 'inherit',
  })
  const connection = await brokerConnection({ stateFile, app: 'inbox', instance })
  try {
    const deadline = Date.now() + 5000
    while (true) {
      const instances = result(await connection.request({ jsonrpc: '2.0', id: 'ready', method: 'broker.ls', params: {} }))
      if (Array.isArray(instances) && instances.some(value => value.instanceId === instance)) break
      if (child.exitCode !== null) throw new ControlError('AppExited', `Inbox exited with ${child.exitCode}`)
      if (Date.now() >= deadline) throw new ControlError('Timeout', 'Inbox did not register')
      // Registration crosses a native process and real socket; fake timers cannot advance it.
      await Bun.sleep(10)
    }
    await runConformance(connection)
  } finally {
    child.kill()
    await child.exited
    await connection.dispose()
    await broker.dispose()
    await rm(directory, { recursive: true, force: true })
  }
}, 20_000)
