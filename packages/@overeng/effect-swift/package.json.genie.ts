// @genie-bootstrap
import { catalog, packageJson, privatePackageDefaults, workspaceMember } from '../../../genie/internal.ts'

export default packageJson(
  {
    name: '@overeng/effect-swift',
    ...privatePackageDefaults,
    exports: {
      '.': './src/compiler.mjs',
      './rpc': './src/rpc.mjs',
      './project': './src/project.mjs',
      './artifacts': './src/artifacts.mjs',
    },
    scripts: { test: 'node --test test/compiler.test.mjs' },
  },
  catalog.compose({ workspace: workspaceMember({ memberPath: 'packages/@overeng/effect-swift' }) }),
)
