// @genie-bootstrap
import { privatePackageDefaults } from '../../../genie/external.ts'
import { catalog, exportEntry, packageJson, workspaceMember } from '../../../genie/internal.ts'

export default packageJson(
  {
    name: '@overeng/device-pairing',
    ...privatePackageDefaults,
    exports: {
      '.': exportEntry(
        { types: './dist/src/wire.d.ts', default: './src/wire.ts' },
        { environment: 'isomorphic-es2024' },
      ),
      './wire': exportEntry(
        { types: './dist/src/wire.d.ts', default: './src/wire.ts' },
        { environment: 'isomorphic-es2024' },
      ),
      './client': exportEntry(
        { types: './dist/src/client.d.ts', default: './src/client.ts' },
        { environment: 'isomorphic-es2024' },
      ),
      './server': exportEntry(
        { types: './dist/src/server.d.ts', default: './src/server.ts' },
        { environment: 'node' },
      ),
      './sqlite': exportEntry(
        { types: './dist/src/sqlite.d.ts', default: './src/sqlite.ts' },
        { environment: 'node' },
      ),
      './conformance/vectors': './conformance/vectors.json',
    },
  },
  catalog.compose({
    workspace: workspaceMember({ memberPath: 'packages/@overeng/device-pairing' }),
    dependencies: {
      external: {
        ...catalog.pick('effect'),
      },
    },
    devDependencies: {
      external: {
        ...catalog.pick('@types/node', '@types/bun', 'typescript', 'vitest', '@effect/vitest'),
      },
    },
  }),
)
