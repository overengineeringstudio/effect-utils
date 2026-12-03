import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { contract } from './contract.ts'
import { generate } from '../src/generate.ts'

generate(contract, {
  out: fileURLToPath(new URL('SwiftFixture', import.meta.url)),
  runtimePath: '../../../../..', check: process.argv.includes('--check'),
  inputs: { 'contract.ts': readFileSync(new URL('contract.ts', import.meta.url), 'utf8') },
})
