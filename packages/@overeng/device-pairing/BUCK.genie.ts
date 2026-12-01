import type { Buck2TypeScriptAdmission } from '../../../genie/buck2/typescript-admissions.ts'
import { buck2TypeScriptPackageProjection } from '../../../genie/buck2/typescript-package-projection.ts'

export const buck2TypeScriptAdmission = {
  dependencyImporter: '//buck2/dependencies:importer_packages_overeng_device_pairing_32bdd0886ae9',
  packageName: '@overeng/device-pairing',
  packagePath: 'packages/@overeng/device-pairing',
  projectionSource: 'packages/@overeng/device-pairing/BUCK.genie.ts',
  sourceRoots: ['src'],
  // Wire tests import the shared conformance vectors that native clients also consume.
  testDataRoots: [{ root: 'conformance', extensions: ['.json'] }],
  workspaceSiblings: [],
  authorities: [
    {
      declarationEntrypoint: 'src/wire.d.ts',
      projectFile: 'tsconfig.json',
      projectInputs: ['conformance/vectors.json'],
    },
  ],
  tests: [{ name: 'test', runner: 'vitest' }],
} as const satisfies Buck2TypeScriptAdmission

export default buck2TypeScriptPackageProjection(buck2TypeScriptAdmission)
