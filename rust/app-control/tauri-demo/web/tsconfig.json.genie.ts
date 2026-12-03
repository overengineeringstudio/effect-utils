import { baseTsconfigCompilerOptions, tsconfigJson } from '../../../../genie/internal.ts'

export default tsconfigJson({
  compilerOptions: {
    ...baseTsconfigCompilerOptions,
    module: 'ESNext',
    moduleResolution: 'Bundler',
    lib: ['ES2024', 'DOM', 'ESNext.Disposable'],
    allowImportingTsExtensions: true,
    rootDir: '../..',
    noEmit: true,
  },
  include: ['client.ts'],
})
