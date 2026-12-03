import type { Buck2TypeScriptAdmission } from '../../../genie/buck2/typescript-admissions.ts'
import { buck2TypeScriptPackageProjection } from '../../../genie/buck2/typescript-package-projection.ts'
import { nativeModules } from './native-module.ts'

export const buck2TypeScriptAdmission = {
  dependencyImporter: '//buck2/dependencies:importer_packages_overeng_app_control_e7bf432cf278',
  packageName: '@overeng/app-control',
  packagePath: 'packages/@overeng/app-control',
  projectionSource: 'packages/@overeng/app-control/BUCK.genie.ts',
  sourceRoots: ['src', 'test'],
  runtimeFiles: ['bin/appctl', ...nativeModules.map((module) => `native/${module}.js`)],
  testDataRoots: [{ root: 'test', extensions: ['.json'] }],
  workspaceSiblings: [],
  authorities: [
    {
      declarationEntrypoint: 'src/index.d.ts',
      projectFile: 'tsconfig.json',
      projectInputs: [
        'test/fixtures/seed.json',
        'test/fixtures/sync-seed.json',
        'test/fixtures/details.json',
        'test/fixtures/remote.json',
      ],
    },
  ],
  tests: [{ name: 'test', runner: 'vitest' }],
} as const satisfies Buck2TypeScriptAdmission

export default buck2TypeScriptPackageProjection(buck2TypeScriptAdmission)
