import assert from 'node:assert/strict'

import { startBroker } from './broker.ts'
import { Control, defineApp, standard } from './index.ts'
import { appctl } from './vite.ts'

assert.equal(appctl().apply, 'serve')
assert.equal(typeof defineApp, 'function')
assert.equal(typeof standard, 'function')
assert.equal(typeof startBroker, 'function')
assert.match(
  new Control({ app: 'node-loader', build: { id: 'node' } }).identity.build.machineVersion,
  /^node-[0-9a-f]{12}$/,
)
console.log(`Node ${process.versions.node}: Vite plugin and core loaded with native type stripping`)
