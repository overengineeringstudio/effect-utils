import {
  assertPublishedPackageClosure,
  type PublishedPackageManifest,
} from '../../genie/buck2/package-product-inventory.ts'
import {
  productBuildCapabilities,
  productLinuxBuildCapabilities,
} from '../../genie/buck2/product-capabilities.ts'
import { projectBuckProductSourcePaths } from '../../genie/buck2/product-source-paths.ts'
import { rootWorkspacePackages } from '../../package.json.genie.ts'
import aiGatewayEdgePkg from '../../packages/@overeng/ai-gateway-edge/package.json.genie.ts'
import buck2ToolsPkg from '../../packages/@overeng/buck2-tools/package.json.genie.ts'
import ciToolsPkg from '../../packages/@overeng/ci-tools/package.json.genie.ts'
import geniePkg from '../../packages/@overeng/genie/package.json.genie.ts'
import { projectionArtifact } from '../../packages/@overeng/genie/src/runtime/mod.ts'
import { inputReadFileSync as readFileSync } from '../../packages/@overeng/genie/src/runtime/node/inputs.ts'
import type { WorkspacePackageLike } from '../../packages/@overeng/genie/src/runtime/package-json/mod.ts'
import ghCiUtilsPkg from '../../packages/@overeng/gh-ci-utils/package.json.genie.ts'
import megarepoPkg from '../../packages/@overeng/megarepo/package.json.genie.ts'
import notionCliPkg from '../../packages/@overeng/notion-cli/package.json.genie.ts'
import notionMdPkg from '../../packages/@overeng/notion-md/package.json.genie.ts'
import npmReleasePkg from '../../packages/@overeng/npm-release/package.json.genie.ts'
import oxcConfigPkg from '../../packages/@overeng/oxc-config/package.json.genie.ts'
import tuiStoriesPkg from '../../packages/@overeng/tui-stories/package.json.genie.ts'

const javascriptProducts = [
  [
    'ai-gateway-edge',
    'ai-gateway-edge.js',
    'packages/@overeng/ai-gateway-edge',
    'ai-gateway-edge-candidate',
  ],
  ['ci-tools', 'ci-tools.js', 'packages/@overeng/ci-tools', 'ci-tools-candidate'],
  ['genie', 'genie.js', 'packages/@overeng/genie', 'genie-candidate'],
  [
    'genie-bootstrap-closure-check',
    'genie-bootstrap-closure-check.js',
    'packages/@overeng/genie',
    'genie-bootstrap-closure-check-candidate',
  ],
  ['gh-ci-utils', 'gh-ci-utils.js', 'packages/@overeng/gh-ci-utils', 'gh-ci-utils-candidate'],
  ['megarepo', 'mr.js', 'packages/@overeng/megarepo', 'megarepo-candidate'],
  ['notion-cli', 'notion.js', 'packages/@overeng/notion-cli', 'notion-cli-candidate'],
  [
    'notion-db-runtime',
    'notion-db.js',
    'packages/@overeng/notion-cli',
    'notion-db-candidate',
    'packages/@overeng/notion-datasource-sync',
  ],
  ['notion-md', 'notion-md.js', 'packages/@overeng/notion-md', 'notion-md-candidate'],
  ['npm-release', 'npm-release.js', 'packages/@overeng/npm-release', 'npm-release-candidate'],
  ['oxc-config', 'oxc-config.js', 'packages/@overeng/oxc-config', 'oxc-config-candidate'],
  [
    'oxc-config-stylex-upstream-plugin',
    'oxc-config-stylex-upstream-plugin.js',
    'packages/@overeng/oxc-config',
    'oxc-config-stylex-upstream-plugin-candidate',
  ],
  ['tui-stories', 'tui-stories.js', 'packages/@overeng/tui-stories', 'tui-stories-candidate'],
] as const

// Owner package roots include the BUCK declarations, even for notion-db's sibling tree.
// Bootstrap checking and npm release read consumer files only at runtime:
// their bundles have no build-time scripts/ or extra root-file dependencies.
// Root manifests, patches and the Buck helper workspace closure remain explicit.
const sourcePackages: Record<string, WorkspacePackageLike> = {
  'packages/@overeng/ai-gateway-edge': aiGatewayEdgePkg,
  'packages/@overeng/ci-tools': ciToolsPkg,
  'packages/@overeng/gh-ci-utils': ghCiUtilsPkg,
  'packages/@overeng/genie': geniePkg,
  'packages/@overeng/megarepo': megarepoPkg,
  'packages/@overeng/notion-cli': notionCliPkg,
  'packages/@overeng/notion-md': notionMdPkg,
  'packages/@overeng/npm-release': npmReleasePkg,
  'packages/@overeng/oxc-config': oxcConfigPkg,
  'packages/@overeng/tui-stories': tuiStoriesPkg,
}

// Preserve the declared pnpm view's workspace dependencies, not its development sources.
const helperDependencyPaths = projectBuckProductSourcePaths({ pkg: buck2ToolsPkg }).filter(
  (path) => path !== 'packages/@overeng/buck2-tools',
)
const cacheSourcePaths = (pkg: WorkspacePackageLike): readonly string[] =>
  [
    ...new Set([
      ...projectBuckProductSourcePaths({ pkg, additionalPaths: ['patches'] }),
      ...helperDependencyPaths,
    ]),
  ]
    .filter((path) => path !== 'packages/@overeng/buck2-tools')
    .toSorted()

const packageProducts = [
  '@overeng/agent-session-ingest',
  '@overeng/ai-gateway-conformance',
  '@overeng/ai-gateway-edge',
  '@overeng/changelog',
  '@overeng/content-address',
  '@overeng/data-graph',
  '@overeng/devbar',
  '@overeng/effect-ai-claude-cli',
  '@overeng/effect-ai-gateway',
  '@overeng/effect-distributed-lock',
  '@overeng/effect-react',
  '@overeng/effect-rpc-explorer',
  '@overeng/effect-rpc-explorer-react',
  '@overeng/effect-rpc-observer',
  '@overeng/effect-rust',
  '@overeng/rpc-devtools',
  '@overeng/genie',
  '@overeng/meters',
  '@overeng/notion-core',
  '@overeng/notion-effect-client',
  '@overeng/notion-effect-schema',
  '@overeng/notion-md',
  '@overeng/notion-property-write',
  '@overeng/notion-react',
  '@overeng/outline',
  '@overeng/otel-contract',
  '@overeng/restate-effect',
  '@overeng/schema-codegen',
  '@overeng/schema-codegen-swift',
  '@overeng/stylex-tokens',
  '@overeng/tui-core',
  '@overeng/tui-react',
  '@overeng/utils',
  '@overeng/utils-dev',
  '@overeng/utils-storybook',
] as const

const packageManifests = packageProducts.map(
  (name) =>
    JSON.parse(
      readFileSync(`packages/${name}/package.json`, 'utf8'),
    ) as PublishedPackageManifest & {
      readonly version: string
    },
)
const rootPackage = JSON.parse(readFileSync('package.json', 'utf8')) as {
  readonly workspaces: readonly string[]
}
const workspaceNames = new Set(
  rootPackage.workspaces.map((path) => {
    const packageJson: unknown = JSON.parse(readFileSync(`${path}/package.json`, 'utf8'))
    if (
      packageJson === null ||
      typeof packageJson !== 'object' ||
      'name' in packageJson === false ||
      typeof packageJson.name !== 'string'
    ) {
      throw new Error(`Invalid workspace package name in ${path}/package.json`)
    }
    return packageJson.name
  }),
)
assertPublishedPackageClosure({ packages: packageManifests, workspaceNames })

const packageEntries = packageManifests.map((packageJson) => {
  const name = packageJson.name
  const packagePath = `packages/${name}`
  const pkg = rootWorkspacePackages.find((member) => member.data.name === name)
  if (pkg === undefined) {
    throw new Error(`Missing workspace package generator for cache product ${name}`)
  }
  return {
    kind: 'package',
    name,
    outputName: `${name.replace('@', '').replace('/', '-')}.tgz`,
    packagePath,
    packageTreePath: packagePath,
    // Package-local tsconfigs/assets and declared workspace dependencies cover
    // dist-package inputs; shared Buck rules/toolchains remain separate inputs.
    sourcePaths: cacheSourcePaths(pkg),
    target: `effect_utils//${packagePath}:dist-package`,
    version: packageJson.version,
  } as const
})

/**
 * Single inventory of every cache product. `cache.nix` reads it as the target
 * set and `source-recipes.nix` derives the from-source recipe for each entry, so
 * the two cannot drift. Runtime workspace dependencies must also be products;
 * generation rejects an unpublished dependency before publishing a broken closure.
 * It is a header-free JSON projection on purpose: the
 * `genie` that checks it in CI is the pinned product of an earlier commit, so
 * the output must not depend on header rules introduced by the same change.
 */
const buckProductSourceEntries = [
  ...javascriptProducts.map(([name, outputName, packagePath, targetName, packageTreePath]) => {
    const pkg = sourcePackages[packagePath]
    if (pkg === undefined) {
      throw new Error(`Missing workspace package generator for JavaScript cache product ${name}`)
    }
    return {
      kind: 'javascript' as const,
      name,
      outputName,
      packagePath,
      packageTreePath: packageTreePath ?? packagePath,
      target: `effect_utils//${packagePath}:${targetName}`,
      version: '0.0.0',
      sourcePaths: cacheSourcePaths(pkg),
    }
  }),
  ...packageEntries,
]
  .map((product) => ({
    ...product,
    buildCapabilities: productBuildCapabilities(product),
    linuxBuildCapabilities: productLinuxBuildCapabilities(product),
  }))
  .toSorted((left, right) => left.name.localeCompare(right.name))

export default projectionArtifact.json({
  schemaVersion: 1,
  data: buckProductSourceEntries,
  project: (products) => ({
    products,
    schema: 'effect-utils/buck-cache-targets/v1',
  }),
})
