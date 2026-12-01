import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

import { test, expect } from 'vitest'

test('plain Node loads the Vite plugin and shared core without a TS transpiler', async () => {
  const { stdout, stderr } = await promisify(execFile)(process.execPath, [
    new URL('./check-node.ts', import.meta.url).pathname,
  ])
  expect(stderr).toBe('')
  expect(stdout).toContain('Vite plugin and core loaded with native type stripping')
}, 10000)
