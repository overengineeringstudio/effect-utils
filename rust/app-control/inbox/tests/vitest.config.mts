import { fileURLToPath, pathToFileURL } from 'node:url'

const referenceRoot = process.env.APP_CONTROL_PACKAGE_ROOT
if (!referenceRoot) throw new Error('Set APP_CONTROL_PACKAGE_ROOT to the TypeScript app-control reference package')
const reference = pathToFileURL(`${referenceRoot}/`)

export default {
  root: fileURLToPath(reference),
  resolve: {
    alias: { vitest: fileURLToPath(new URL('node_modules/vitest/dist/index.js', reference)) },
  },
  test: {
    include: [fileURLToPath(new URL('./conformance.integration.test.ts', import.meta.url))],
    fileParallelism: false,
    testTimeout: 30_000,
  },
}
