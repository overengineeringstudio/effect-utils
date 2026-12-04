import type { Buck2TypeScriptAdmission } from '../../../genie/buck2/typescript-admissions.ts'
import { buck2TypeScriptPackageProjection } from '../../../genie/buck2/typescript-package-projection.ts'

export const buck2TypeScriptAdmission = {
  dependencyImporter: '//buck2/dependencies:importer_packages_overeng_utils_07fe64e7b8ad',
  packageName: '@overeng/utils',
  packagePath: 'packages/@overeng/utils',
  projectionSource: 'packages/@overeng/utils/BUCK.genie.ts',
  sourceRoots: ['src'],
  workspaceSiblings: [
    {
      packageName: '@overeng/effect-distributed-lock',
      packagePath: 'packages/@overeng/effect-distributed-lock',
      distTarget: '//packages/@overeng/effect-distributed-lock:dist',
    },
    {
      packageName: '@overeng/otel-contract',
      packagePath: 'packages/@overeng/otel-contract',
      distTarget: '//packages/@overeng/otel-contract:dist',
    },
    {
      packageName: '@overeng/utils-dev',
      packagePath: 'packages/@overeng/utils-dev',
      distTarget: '//packages/@overeng/utils-dev:dist',
    },
  ],
  authorities: [
    {
      declarationEntrypoint: 'src/isomorphic/mod.d.ts',
      projectFile: 'tsconfig.json',
      projectInputs: ['src/fixtures/build-identity-goldens.json'],
    },
  ],
  testDataRoots: [{ root: 'patches', extensions: ['.patch'] }],
  tests: [
    {
      name: 'test',
      runner: 'vitest',
      directoryInputs: {
        STYLEX_NEXT_FIXTURE: '//buck2/toolchains:stylex_next_fixture',
      },
      tools: {
        BUN_BIN: '//buck2/toolchains:tool_bun',
        NODE_BIN: '//buck2/toolchains:tool_node',
        PNPM_BIN: '//buck2/toolchains:tool_pnpm',
      },
      // These suites need authority the Buck sandbox intentionally does not grant: otel identity
      // and telemetry spawn `otelite`, cmd runs real children while writing under the repository
      // root, and watch depends on host filesystem notifications and timing. Keep their exact
      // source-side complement visible under `test:utils:unbounded` (decision 0026).
      excludes: [
        'src/browser/__tests__/BroadcastLogger.pw.test.ts',
        'src/isomorphic/otlp-producer.integration.test.ts',
        'src/node/cmd.unit.test.ts',
        // Real loopback HTTP servers and transport disconnects require the source-side host lane.
        'src/node/github-app.integration.test.ts',
        'src/node/otel-delivery.integration.test.ts',
        'src/node/otel-identity.test.ts',
        'src/node/otel-telemetry.test.ts',
        'src/node/watch.unit.test.ts',
        // Installed Node/Vite config and real Git worktree fixtures use the source-side complement.
        'src/node/product-revs.build.test.ts',
        'src/node/vite-build-identity.build.test.ts',
      ],
      sourceOwners: {
        'src/browser/__tests__/BroadcastLogger.pw.test.ts': 'test:pw:utils',
      },
    },
  ],
} as const satisfies Buck2TypeScriptAdmission

export default buck2TypeScriptPackageProjection(buck2TypeScriptAdmission)
