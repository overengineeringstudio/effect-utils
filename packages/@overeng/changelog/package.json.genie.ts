// @genie-bootstrap
import {
  catalog,
  exportEntry,
  firstPartyPackageDefaults,
  packageJson,
  workspaceMember,
  type PackageJsonInputData,
} from '../../../genie/internal.ts'

/**
 * Consumers provide Effect: the contract composes the product's own schemas, so library and
 * product must share one Effect instance.
 */
const peerDepNames = ['@effect/platform-node', 'effect'] as const
const reactPeerNames = ['react', 'react-dom', 'react-aria-components'] as const

export default packageJson(
  {
    name: '@overeng/changelog',
    ...firstPartyPackageDefaults,
    version: '0.1.0',
    type: 'module',
    description:
      'Structured product changelogs: typed entries, versioned build manifests, coverage enforcement and annotated screenshots',
    exports: {
      '.': exportEntry(
        { types: './dist/src/mod.d.ts', default: './src/mod.ts' },
        { environment: 'isomorphic-es2024' },
      ),
      './node': exportEntry(
        { types: './dist/src/node/mod.d.ts', default: './src/node/mod.ts' },
        { environment: 'node' },
      ),
      './vite': exportEntry(
        { types: './dist/src/vite.d.ts', default: './src/vite.ts' },
        { environment: 'node' },
      ),
      './seen': exportEntry(
        { types: './dist/src/seen.d.ts', default: './src/seen.ts' },
        { environment: 'isomorphic-es2024' },
      ),
      './react': exportEntry(
        { types: './dist/src/react.d.ts', default: './src/react.tsx' },
        { environment: 'browser' },
      ),
    },
    bin: { changelog: './src/node/cli-main.ts' },
    peerDependenciesMeta: {
      react: { optional: true },
      'react-dom': { optional: true },
      'react-aria-components': { optional: true },
    },
    publishConfig: {
      access: 'public',
      bin: { changelog: './dist/src/node/cli-main.js' },
      exports: {
        '.': { types: './dist/src/mod.d.ts', default: './dist/src/mod.js' },
        './node': { types: './dist/src/node/mod.d.ts', default: './dist/src/node/mod.js' },
        './vite': { types: './dist/src/vite.d.ts', default: './dist/src/vite.js' },
        './seen': { types: './dist/src/seen.d.ts', default: './dist/src/seen.js' },
        './react': { types: './dist/src/react.d.ts', default: './dist/src/react.js' },
      },
    },
  } satisfies PackageJsonInputData,
  catalog.compose({
    workspace: workspaceMember({ memberPath: 'packages/@overeng/changelog' }),
    devDependencies: {
      external: catalog.pick(
        ...peerDepNames,
        '@effect/vitest',
        '@types/node',
        '@types/react',
        '@types/react-dom',
        ...reactPeerNames,
        'happy-dom',
        'typescript',
        'vite',
        'vitest',
      ),
    },
    peerDependencies: { external: catalog.peers(...peerDepNames, 'vite', ...reactPeerNames) },
  }),
)
