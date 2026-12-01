// @genie-bootstrap
import {
  catalog,
  exportEntry,
  packageJson,
  workspaceMember,
  type PackageJsonInputData,
} from '../../../genie/internal.ts'

const entries = {
  '.': ['index', 'isomorphic-es2024'],
  './effect-atom': ['effect-atom/index', 'browser'],
  './react': ['react/index', 'browser'],
  './vite': ['vite', 'node'],
  './enable': ['enable', 'browser'],
  './broker': ['broker', 'node'],
  './client': ['client', 'node'],
  './transports/broker-client': ['transports/broker-client', 'isomorphic-es2024'],
  './cli': ['cli', 'node'],
} as const

export default packageJson(
  {
    name: '@overeng/app-control',
    version: '0.1.0',
    type: 'module',
    packageManager: 'pnpm@12.24.0',
    license: 'MIT',
    description: 'Typed application commands, observable queries, and development remote control',
    peerDependenciesMeta: { react: { optional: true }, '@types/react': { optional: true } },
    exports: Object.fromEntries(
      Object.entries(entries).map(([name, [path, environment]]) => [
        name,
        exportEntry(
          {
            types: `./src/${path}.ts`,
            ...(environment === 'node'
              ? { default: `./native/${path}.js` }
              : { node: `./native/${path}.js`, default: `./src/${path}.ts` }),
          },
          { environment },
        ),
      ]),
    ),
    bin: { appctl: './bin/appctl' },
    files: ['src', 'dist', 'native/**/*.js', 'bin', 'README.md'],
    scripts: {
      test: 'CI=1 vitest run',
      typecheck: 'tsc --noEmit',
      'check:node': 'node src/check-node.ts',
    },
    publishConfig: {
      access: 'public',
      exports: Object.fromEntries(
        Object.entries(entries).map(([name, [path]]) => [
          name,
          { types: `./dist/src/${path}.d.ts`, default: `./dist/src/${path}.js` },
        ]),
      ),
    },
  } satisfies PackageJsonInputData,
  catalog.compose({
    workspace: workspaceMember({ memberPath: 'packages/@overeng/app-control' }),
    dependencies: { external: catalog.pick('ajv') },
    devDependencies: {
      external: catalog.pick(
        'effect',
        'react',
        'react-dom',
        '@types/react-dom',
        'happy-dom',
        '@types/react',
        '@types/node',
        'typescript',
        'vitest',
      ),
    },
    peerDependencies: { external: catalog.pick('effect', 'react', '@types/react') },
  }),
)
