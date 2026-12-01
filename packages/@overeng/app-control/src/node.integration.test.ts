import { execFile } from 'node:child_process'
import { cp, mkdir, mkdtemp, realpath, rm, symlink } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

import { test, expect } from 'vitest'

test('plain Node loads the Vite plugin and shared core without a TS transpiler', async () => {
  const { stdout, stderr } = await promisify(execFile)(process.execPath, [
    new URL('./check-node.ts', import.meta.url).pathname,
  ])
  expect(stderr).toBe('')
  expect(stdout).toContain('Vite plugin and core loaded with native type stripping')
}, 10000)

test('installed Node exports and CLI never ask Node to strip TypeScript in node_modules', async () => {
  const root = fileURLToPath(new URL('../', import.meta.url))
  const temporary = await mkdtemp(join(tmpdir(), 'appctl-installed-'))
  const installed = join(temporary, 'node_modules', '@overeng', 'app-control')
  try {
    await mkdir(installed, { recursive: true })
    for (const file of ['package.json', 'native', 'bin'])
      await cp(join(root, file), join(installed, file), { recursive: true })
    for (const dependency of ['effect', 'react', 'ajv'])
      await symlink(
        await realpath(join(root, 'node_modules', dependency)),
        join(temporary, 'node_modules', dependency),
        'dir',
      )
    const { stdout, stderr } = await promisify(execFile)(
      process.execPath,
      [
        '--input-type=module',
        '--eval',
        `import assert from 'node:assert/strict';
       import * as core from '@overeng/app-control';
       import * as atom from '@overeng/app-control/effect-atom';
       import * as react from '@overeng/app-control/react';
       import * as vite from '@overeng/app-control/vite';
       import * as broker from '@overeng/app-control/broker';
       import * as client from '@overeng/app-control/client';
       import '@overeng/app-control/enable';
       import '@overeng/app-control/transports/broker-client';
       import '@overeng/app-control/cli';
       assert.equal(typeof core.defineApp, 'function');
       assert.equal(typeof atom.AtomApp.make, 'function');
       assert.equal(typeof react.reducerApp, 'function');
       assert.equal(vite.appctl().apply, 'serve');
       assert.equal(typeof broker.startBroker, 'function');
       assert.equal(typeof client.createClient, 'function');
       console.log('installed exports loaded');`,
      ],
      { cwd: temporary },
    )
    expect(stderr).toBe('')
    expect(stdout).toContain('installed exports loaded')
    const help = await promisify(execFile)(
      process.execPath,
      [join(installed, 'bin', 'appctl'), '--help'],
      { cwd: temporary },
    )
    expect(help.stderr).toBe('')
    expect(help.stdout).toContain('appctl')
  } finally {
    await rm(temporary, { recursive: true, force: true })
  }
}, 20000)
