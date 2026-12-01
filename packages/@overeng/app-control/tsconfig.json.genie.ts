import {
  baseTsconfigCompilerOptions,
  packageTsconfigCompilerOptions,
  nodeTypes,
} from '../../../genie/internal.ts'
import { tsconfigJson } from '../genie/src/runtime/mod.ts'

export default tsconfigJson({
  compilerOptions: {
    ...baseTsconfigCompilerOptions,
    ...packageTsconfigCompilerOptions,
    ...nodeTypes,
    module: 'NodeNext',
    moduleResolution: 'NodeNext',
    lib: ['ESNext', 'DOM', 'DOM.Iterable'],
    noEmit: true,
    erasableSyntaxOnly: true,
    allowImportingTsExtensions: true,
  },
  include: ['src/**/*.ts', 'test/**/*.ts', 'test/**/*.json'],
})
