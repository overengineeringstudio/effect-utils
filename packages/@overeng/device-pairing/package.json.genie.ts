// @genie-bootstrap
import { privatePackageDefaults } from '../../../genie/external.ts'
import { catalog, exportEntry, packageJson, workspaceMember } from '../../../genie/internal.ts'
import effectSwiftPkg from '../effect-swift/package.json.genie.ts'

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
      './cli': exportEntry(
        { types: './dist/src/cli.d.ts', default: './src/cli.ts' },
        { environment: 'node' },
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
      './conformance/generate': './conformance/generate.mjs',
    },
    scripts: { 'generate:pairing': 'node conformance/generate.mjs' },
  },
  catalog.compose({
    workspace: workspaceMember({ memberPath: 'packages/@overeng/device-pairing' }),
    dependencies: {
      workspace: [effectSwiftPkg],
      external: {
        ...catalog.pick('effect'),
        'qrcode-terminal': '0.12.0',
        '@types/qrcode-terminal': '0.12.2',
      },
    },
    devDependencies: {
      external: {
        ...catalog.pick('@types/node', '@types/bun', 'typescript', 'vitest', '@effect/vitest'),
      },
    },
  }),
)
