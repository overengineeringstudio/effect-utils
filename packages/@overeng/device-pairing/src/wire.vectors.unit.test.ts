import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

import { expect, it } from 'vitest'

import vectors from '../conformance/vectors.json' with { type: 'json' }

it('keeps the pairing vector builder and published corpus byte-equivalent', () => {
  const actual = execFileSync(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      'import { makeVectors } from "./vectors.mjs"; process.stdout.write(JSON.stringify(makeVectors(), null, 2) + "\\n")',
    ],
    {
      cwd: fileURLToPath(new URL('../conformance/', import.meta.url)),
      encoding: 'utf8',
    },
  )
  expect(actual).toBe(JSON.stringify(vectors, null, 2) + '\n')
})
