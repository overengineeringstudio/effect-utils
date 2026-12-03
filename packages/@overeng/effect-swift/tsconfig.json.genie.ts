import { baseTsconfigCompilerOptions, packageTsconfigCompilerOptions } from '../../../genie/internal.ts'
import { tsconfigJson } from '../genie/src/runtime/mod.ts'

export default tsconfigJson({
  compilerOptions: { ...baseTsconfigCompilerOptions, ...packageTsconfigCompilerOptions, noEmit: true },
  include: ['src/**/*', 'conformance/*.ts'], references: [],
})
