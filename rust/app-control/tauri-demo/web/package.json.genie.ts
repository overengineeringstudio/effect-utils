import { packageJson } from '../../../../genie/internal.ts'

// Standalone native-consumer fixture, not a published root workspace package.
export default packageJson({
  name: 'inbox-tauri-web-bindings',
  private: true,
  type: 'module',
  dependencies: { '@tauri-apps/api': '2.13.0' },
})
