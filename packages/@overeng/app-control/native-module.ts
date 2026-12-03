import { createHash } from 'node:crypto'

import * as Bun from 'bun'

import type { GenieOutput } from '../../../genie/internal.ts'
import { inputReadFileSync as readFileSync } from '../genie/src/runtime/node/inputs.ts'

/** Runtime modules mirrored for Node's installed-package boundary, excluding tests. */
export const nativeModules = [
  'app',
  'async',
  'broker',
  'cli',
  'client',
  'config',
  'effect-atom/index',
  'enable',
  'index',
  'native',
  'poll',
  'protocol',
  'react/index',
  'registry',
  'schema',
  'transports/broker-client',
  'transports/node-websocket',
  'vite',
] as const

/** Generate JavaScript without bundling peers or changing module identity. */
export const nativeModule = async (
  module: (typeof nativeModules)[number],
): Promise<
  GenieOutput<{
    source: string
    compiler: string
    fingerprint: string
  }>
> => {
  const source = `packages/@overeng/app-control/src/${module}.ts`
  const input = readFileSync(source, 'utf8')
  const options = {
    target: 'node',
    format: 'esm',
    packages: 'external',
    minify: false,
    // Installed modules must check the runtime environment, not the generator's.
    define: { 'process.env.NODE_ENV': 'process.env.NODE_ENV' },
  } as const
  const fingerprint = createHash('sha256')
    .update(
      JSON.stringify({
        compiler: Bun.version,
        options,
        input,
        generator: readFileSync('packages/@overeng/app-control/native-module.ts', 'utf8'),
      }),
    )
    .digest('hex')
  const result = await Bun.build({
    ...options,
    entrypoints: [source],
    plugins: [
      {
        name: 'relative-javascript-imports',
        setup(build) {
          build.onResolve({ filter: /^\.\.?\/.*\.ts$/ }, (args) => ({
            path: `${args.path.slice(0, -3)}.js`,
            external: true,
          }))
        },
      },
    ],
  })
  if (result.success === false)
    throw new Error(result.logs.map((message) => message.message).join('\n'))
  const output = result.outputs[0]
  if (output === undefined || result.outputs.length !== 1)
    throw new Error(`Expected one JavaScript module for ${source}`)
  const javascript = (await output.text()).replace(/^#![^\n]*(?:\n|$)/, '')
  return {
    data: { source, compiler: Bun.version, fingerprint },
    stringify: () =>
      `// Generated from ${source}; do not edit.\n// Regenerate: devenv tasks run genie:run\n// Bun ${Bun.version}; input sha256:${fingerprint}\n${javascript}`,
  }
}
