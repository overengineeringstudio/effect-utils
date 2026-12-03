// @genie-bootstrap
import { catalog, exportEntry, packageJson, workspaceMember } from '../../../genie/internal.ts'

export default packageJson({
  name: '@overeng/effect-swift', version: '0.1.0', type: 'module', license: 'Apache-2.0',
  scripts: { 'generate': 'bun conformance/generate.ts', 'generate:check': 'bun conformance/generate.ts --check', 'test': 'vitest run', 'test:conformance': 'bun conformance/check.ts', 'test:swift': 'swift test --package-path conformance/SwiftFixture' },
  exports: { '.': exportEntry({ types: './src/mod.ts', default: './src/mod.ts' }, { environment: 'node' }) },
}, catalog.compose({
  workspace: workspaceMember({ memberPath: 'packages/@overeng/effect-swift' }),
  devDependencies: { external: catalog.pick('effect', 'typescript', 'vitest', '@types/node') },
  peerDependencies: { external: catalog.peers('effect') },
}))
