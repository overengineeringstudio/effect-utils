#!/usr/bin/env node
import { spawnSync } from 'node:child_process'
import { existsSync, readFileSync, writeSync } from 'node:fs'
import { posix } from 'node:path'

const root = process.argv[2]
if (root === undefined) {
  console.error(`usage: ${process.argv[1]} REPO_ROOT`)
  process.exit(2)
}

const evaluatedTaskJson = process.env.DEVENV_TASKS_JSON
const ciUnitTest = process.env.EFFECT_UTILS_CI_TEST === '1'
let taskJson
if (evaluatedTaskJson === undefined) {
  const devenv = process.env.DEVENV_BIN ?? 'devenv'
  const result = spawnSync(devenv, ['--no-reload', 'tasks', 'list', '--json'], {
    cwd: root,
    encoding: 'utf8',
    env: { ...process.env, DEVENV_TUI: 'false' },
    maxBuffer: 32 * 1024 * 1024,
  })
  if (result.error !== undefined) throw result.error
  if (result.status !== 0) {
    process.stderr.write(result.stderr)
    console.error(`devenv tasks list --json failed with exit ${result.status}`)
    process.exit(result.status ?? 1)
  }
  // `tasks list --json` is presentation-only: it omits executable paths.
  // Read the full evaluated config it just refreshed, as task-guards:check does.
  taskJson = readFileSync(`${root}/.devenv/gc/task-config-devenv-config-task-config`, 'utf8')
} else {
  taskJson = readFileSync(evaluatedTaskJson, 'utf8')
}

let document
try {
  document = JSON.parse(taskJson)
} catch (error) {
  console.error('devenv tasks list --json did not return valid JSON')
  console.error(error)
  process.exit(1)
}

const rawTasks =
  Array.isArray(document) === true
    ? document.map((task) => [task.name, task])
    : Array.isArray(document.tasks) === true
      ? document.tasks.map((task) => [task.name, task])
      : Object.entries(document.tasks ?? document)

const tasks = new Map()
for (const [key, value] of rawTasks) {
  if (value === null || typeof value !== 'object') continue
  const name = value.name ?? key
  if (typeof name !== 'string') continue
  tasks.set(name, value)
}

const dependencyName = (dependency) => {
  const value = typeof dependency === 'string' ? dependency : dependency?.name
  if (typeof value !== 'string') return undefined
  return value.replace(/@(started|ready|succeeded|completed)$/, '')
}
const dependencies = new Map([...tasks.keys()].map((name) => [name, new Set()]))
const ensureTask = (name) => {
  if (dependencies.has(name) === false) dependencies.set(name, new Set())
}
const missingDependencies = []
for (const [name, task] of tasks) {
  for (const dependency of task.after ?? []) {
    const upstream = dependencyName(dependency)
    if (upstream === undefined) continue
    ensureTask(upstream)
    if (tasks.has(upstream) === false) missingDependencies.push(`${name}.after -> ${upstream}`)
    dependencies.get(name).add(upstream)
  }
  for (const dependency of task.before ?? []) {
    const downstream = dependencyName(dependency)
    if (downstream === undefined) continue
    if (tasks.has(downstream) === false) missingDependencies.push(`${name}.before -> ${downstream}`)
    ensureTask(downstream)
    dependencies.get(downstream).add(name)
  }
}

let testCount = 0
const ok = ({ condition, name, detail = '' }) => {
  if (condition === false) {
    // stderr may share a nonblocking pipe with buffered stdout; drain before exit.
    const diagnostic = Buffer.from(
      `not ok ${testCount + 1} - ${name}${detail === '' ? '' : `: ${detail}`}\n`,
    )
    const pause = new Int32Array(new SharedArrayBuffer(4))
    let offset = 0
    while (offset < diagnostic.length) {
      try {
        const written = writeSync(2, diagnostic, offset, diagnostic.length - offset)
        if (written === 0) throw new Error('task guard diagnostic write made no progress')
        offset += written
      } catch (error) {
        if (error.code === 'EINTR') continue
        if (error.code !== 'EAGAIN' && error.code !== 'EWOULDBLOCK') throw error
        Atomics.wait(pause, 0, 0, 5)
      }
    }
    process.exit(1)
  }
  testCount += 1
  console.log(`ok ${testCount} - ${name}`)
}
ok({
  condition: missingDependencies.length === 0,
  name: 'every task dependency resolves to an evaluated task',
  detail: missingDependencies.join(', '),
})
if (process.env.DEVENV_TASK_GRAPH_DEPENDENCIES_ONLY === '1') process.exit(0)
const requireTask = (name) => {
  const task = tasks.get(name)
  ok({ condition: task !== undefined, name: `evaluated graph contains ${name}` })
  return task
}
const reaches = ({ start, target }) => {
  const seen = new Set()
  const visit = (name) => {
    if (name === target) return true
    if (seen.has(name) === true) return false
    seen.add(name)
    return [...(dependencies.get(name) ?? [])].some(visit)
  }
  return visit(start)
}

const unitExcludedTaskPatterns = [
  /^storybook(?::|$)/u,
  /^netlify(?::|$)/u,
  /^workflow-report(?::|$)/u,
  /^test:pw(?::|$)/u,
  /^test:(?:notion-integration|restate-integration)(?::|$)/u,
  /^test:(?:consumer-smoke|megarepo-cold-gc)(?::|$)/u,
  /^weaver:live-check(?::|$)/u,
  /^buck2:editor:publish:(?:batch|consumer|restate-effect|otel-contract|playwright)(?::|$)/u,
]
const unitExcludesTask = (name) => unitExcludedTaskPatterns.some((pattern) => pattern.test(name))
if (ciUnitTest === true) {
  const forbiddenTasks = [...tasks.keys()].filter(unitExcludesTask)
  ok({
    condition: forbiddenTasks.length === 0,
    name: 'unit profile excludes deploy, browser, live integration and consumer aggregate tasks',
    detail: forbiddenTasks.join(', '),
  })
}

// Catch nested task calls that are invisible to devenv's after/before graph.
// Keep this cheap: direct `devenv tasks run` lines, literal task names and
// literal shell arrays (the Notion regression's "${tasks[@]}" shape), not a
// general shell interpreter. Fixture/stub commands embedded in strings are
// deliberately outside this scan.
if (ciUnitTest === true && tasks.has('devenv-modules:test') === true) {
  const catalog = JSON.parse(readFileSync(`${root}/genie/ci-workflow/test-platforms.json`, 'utf8'))
  const platform = process.env.EFFECT_UTILS_TEST_PLATFORM
  const entries =
    platform === 'darwin'
      ? catalog.moduleScripts.darwin
      : [...catalog.moduleScripts.darwin, ...catalog.moduleScripts.neutral]
  const missingCalls = []
  for (const { script, fullProfileOnly } of entries) {
    if (fullProfileOnly === true) continue
    const source = readFileSync(`${root}/nix/devenv-modules/tasks/shared/tests/${script}`, 'utf8')
    const arrays = new Map(
      [...source.matchAll(/^\s*(\w+)=\(\s*\n([\s\S]*?)^\s*\)/gmu)].map((match) => [
        match[1],
        match[2],
      ]),
    )
    for (const command of source.matchAll(/^\s*devenv\s+tasks\s+run\b((?:\\\n|[^\n])*)/gmu)) {
      const argumentsText = command[1].replace(
        /\$\{(\w+)\[@\]\}/gu,
        (_, name) => arrays.get(name) ?? '',
      )
      for (const name of argumentsText.match(/[\w-]+(?::[\w-]+)+/gu) ?? []) {
        if (tasks.has(name) === false) missingCalls.push(`${script} -> ${name}`)
      }
    }
  }
  ok({
    condition: missingCalls.length === 0,
    name: 'unit-selected module scripts call only tasks in the unit profile',
    detail: missingCalls.join(', '),
  })
}
if (process.env.DEVENV_TASK_GRAPH_SCRIPT_CALLS_ONLY === '1') process.exit(0)

for (const name of [
  'check:quick',
  'check:all',
  'nix:check:quick',
  'nix:buck2-artifact-import:check',
  'nix:javascript-product-import:check',
  'nix:flake:eval',
  'setup:strict',
  'genie:run',
  'genie:check',
  'mr:apply',
  'buck2:providers:check',
  'buck2:quick',
  'buck2:all',
  'buck2:capabilities:test',
  'check:buck2-producer-overlap',
  'buck2:typescript:materialize-dist',
  'buck2:editor:bootstrap',
  'buck2:editor:materialize',
  'buck2:editor:authority',
  'buck2:editor:publish',
  'buck2:editor:check',
  ...(ciUnitTest === true
    ? []
    : [
        'buck2:editor:publish:restate-effect',
        'buck2:editor:publish:otel-contract',
        'buck2:editor:publish:playwright',
      ]),
  'buck2:editor:publish:test',
  'test:run',
  'test:buck2:unit',
])
  requireTask(name)
ok({
  condition: reaches({ start: 'check:quick', target: 'buck2:capabilities:test' }),
  name: 'check:quick exercises real capability publication across long-lived daemons',
})
if (ciUnitTest === false) {
  requireTask('test:notion-integration:ci-skip')
  for (const checkTask of ['check:quick', 'check:all']) {
    ok({
      condition: reaches({ start: checkTask, target: 'test:notion-integration:ci-skip' }),
      name: `${checkTask} retains full-profile Notion CI-skip coverage`,
    })
  }
}
for (const name of [
  'ts:check',
  'ts:check:strict',
  'ts:build',
  'ts:build-watch',
  'ts:emit',
  'pnpm:install',
  'pnpm:link-native-node-packages',
]) {
  ok({
    condition: tasks.has(name) === false,
    name: `${name} is absent after its Buck authority cutover`,
  })
}
for (const name of ['mr:setup', 'mr:check', 'mr:lock-sync-check', 'mr:source-policy-check']) {
  ok({
    condition: tasks.has(name) === false,
    name: `${name} is absent after the standalone check-surface cut`,
  })
}
for (const name of ['nix:build', 'nix:check']) {
  ok({
    condition: tasks.has(name) === false,
    name: `${name} is absent without repository pnpm FOD producers`,
  })
}

for (const lifecycle of ['buck2:editor:release', 'worktree:teardown']) {
  requireTask(lifecycle)
  ok({
    condition: dependencies.get(lifecycle).size === 0,
    name: `${lifecycle} does not build or publish dependencies`,
  })
  for (const name of tasks.keys()) {
    if (name === lifecycle) continue
    ok({
      condition: reaches({ start: name, target: lifecycle }) === false,
      name: `${name} never schedules ${lifecycle}`,
    })
  }
}

const visiting = new Set()
const visited = new Set()
const visitAcyclic = (name) => {
  if (visiting.has(name) === true) throw new Error(`cycle reaches ${name}`)
  if (visited.has(name) === true) return
  visiting.add(name)
  for (const dependency of dependencies.get(name) ?? []) visitAcyclic(dependency)
  visiting.delete(name)
  visited.add(name)
}
try {
  for (const name of dependencies.keys()) visitAcyclic(name)
  ok({ condition: true, name: 'evaluated task graph is acyclic' })
} catch (error) {
  ok({ condition: false, name: 'evaluated task graph is acyclic', detail: error.message })
}

const materializer = 'buck2:typescript:materialize-dist'
for (const [checkTask, aggregateTask] of [
  ['check:quick', 'buck2:quick'],
  ['check:all', 'buck2:all'],
]) {
  ok({
    condition: reaches({ start: checkTask, target: aggregateTask }),
    name: `${checkTask} reaches ${aggregateTask}`,
  })
  ok({
    condition: reaches({ start: checkTask, target: 'check:buck2-producer-overlap' }),
    name: `${checkTask} reaches the Buck producer overlap guard`,
  })
}
ok({
  condition:
    reaches({ start: 'check:quick', target: 'buck2:editor:publish:standalone-staging:quick' }) &&
    reaches({ start: 'buck2:editor:publish:standalone-staging:quick', target: 'buck2:quick' }) &&
    reaches({ start: 'check:quick', target: 'buck2:editor:publish:standalone-staging' }) === false,
  name: 'check:quick completes its Buck writer before standalone publication reads mutable outputs',
})
ok({
  condition:
    reaches({ start: 'lint:check:standalone-staging', target: 'buck2:quick' }) === false &&
    reaches({ start: 'lint:check', target: 'buck2:quick' }) === false,
  name: 'standalone lint does not select the quick Buck aggregate',
})
ok({
  condition:
    readFileSync(requireTask('check:quick:standalone-staging').command, 'utf8') ===
    readFileSync(requireTask('lint:check:standalone-staging').command, 'utf8'),
  name: 'quick and standalone lint execute the same staging guard payload',
})
for (const checkTask of ['check:quick', 'check:all']) {
  ok({
    condition: reaches({ start: checkTask, target: 'nix:check:quick' }),
    name: `${checkTask} reaches the Nix artifact-import aggregate`,
  })
  for (const importTask of [
    'nix:buck2-artifact-import:check',
    'nix:javascript-product-import:check',
  ]) {
    ok({
      condition: reaches({ start: checkTask, target: importTask }),
      name: `${checkTask} reaches ${importTask}`,
    })
  }
  ok({
    condition: reaches({ start: checkTask, target: 'buck2:nix-bridge:check' }) === false,
    name: `${checkTask} does not realize a repository product`,
  })
  ok({
    condition: reaches({ start: checkTask, target: 'nix:flake:check' }) === false,
    name: `${checkTask} does not run unrestricted flake checks`,
  })
}
ok({
  condition: reaches({ start: 'check:all', target: 'nix:flake:eval' }),
  name: 'check:all evaluates every flake output',
})
ok({
  condition: reaches({ start: 'nix:flake:eval', target: 'buck2:nix-bridge:check' }) === false,
  name: 'nix:flake:eval does not realize a repository product',
})
ok({
  condition: reaches({ start: 'nix:flake:eval', target: 'genie:check' }),
  name: 'nix:flake:eval waits for source-side generation freshness',
})
// Source-side generator freshness needs the minimal root dependency view, never
// materialization or broader publication (TT-148).
ok({
  condition: dependencies.get('genie:check')?.has('buck2:editor:bootstrap') === true,
  name: 'genie:check directly depends on the source-generator bootstrap',
})
ok({
  condition: tasks.has('buck2:editor:publish:test:all') === false,
  name: 'source-test chains retain pipelined scoped publication without a union barrier',
})
for (const entrypoint of ['lint:fix', 'genie:run', 'genie:check', 'setup:strict']) {
  requireTask(entrypoint)
  for (const publisher of [...tasks.keys()].filter(
    (name) =>
      name === 'buck2:editor:materialize' ||
      name === 'buck2:editor:publish' ||
      name.startsWith('buck2:editor:publish:'),
  )) {
    ok({
      condition: reaches({ start: entrypoint, target: publisher }) === false,
      name: `${entrypoint} never implicitly schedules ${publisher}`,
    })
  }
}
for (const checkTask of ['check:quick', 'check:all']) {
  ok({
    condition: reaches({ start: checkTask, target: 'mr:apply' }) === false,
    name: `${checkTask} does not reach mr:apply`,
  })
}
// `test:run` must schedule the one Buck aggregate and the source-side chains which own
// packages absent from the authority plus admitted lanes' exact unbounded complements. Either
// edge going missing would silently omit a disjoint side of the test partition.
const testRunDependencies = [...(dependencies.get('test:run') ?? [])]
ok({
  condition: testRunDependencies.includes('test:buck2:unit'),
  name: 'test:run executes the Buck-owned bounded partition',
})
ok({
  condition: testRunDependencies.some((name) => name.startsWith('test:run:chain:') === true),
  name: 'test:run executes the source-owned complement partition',
})
ok({
  condition:
    [...(dependencies.get('test:buck2:unit') ?? [])].join('\n') === 'genie:check' &&
    reaches({ start: 'test:buck2:unit', target: 'buck2:editor:publish:test' }) === false &&
    reaches({ start: 'buck2:editor:publish:test', target: 'test:buck2:unit' }) === false,
  name: 'bounded tests and collection prebuild run alongside editor publication after freshness',
})
const boundedTestCommand = requireTask('test:buck2:unit').command
if (typeof boundedTestCommand === 'string') {
  const commandBody =
    existsSync(boundedTestCommand) === true ? readFileSync(boundedTestCommand, 'utf8') : ''
  // trace.exec emits mutually exclusive traced and untraced copies of the task.
  // Require exactly one prebuild before each copy's verdict, not one in the wrapper.
  const verdictBranches = commandBody.split('exec "$BUCK2_BIN" test')
  ok({
    condition:
      verdictBranches.length > 1 &&
      verdictBranches.at(-1).includes('--prebuild-only') === false &&
      verdictBranches
        .slice(0, -1)
        .every(
          (branch) =>
            branch.includes('packages/@overeng/utils-dev/src/check-baseline-test-collection.ts') &&
            branch.split('--prebuild-only').length === 2,
        ),
    name: 'the bounded aggregate prebuilds collection once before its single test invocation',
    detail: boundedTestCommand,
  })
}
const genieBuckTestCommand = requireTask('genie:buck2:test').command
if (typeof genieBuckTestCommand === 'string') {
  const commandBody =
    existsSync(genieBuckTestCommand) === true ? readFileSync(genieBuckTestCommand, 'utf8') : ''
  ok({
    condition:
      commandBody.includes(' test ./genie/buck2/') &&
      commandBody.includes(' ./scripts/editor-view-authority.unit.test.ts') &&
      commandBody.includes(' test genie/buck2/') === false,
    name: 'Genie Buck tests use an explicit source directory, not a staged-copy substring filter',
    detail: genieBuckTestCommand,
  })
}
const rustGeneratorTestCommand = requireTask('buck2:rust:generators:test').command
if (typeof rustGeneratorTestCommand === 'string') {
  const commandBody =
    existsSync(rustGeneratorTestCommand) === true
      ? readFileSync(rustGeneratorTestCommand, 'utf8')
      : ''
  ok({
    condition:
      commandBody.includes(' test ./buck2/rust/') &&
      commandBody.includes(' test buck2/rust/') === false,
    name: 'Rust generator tests use an explicit source directory without excluding integration files',
    detail: rustGeneratorTestCommand,
  })
}
const collectionGateCommand = requireTask('test:run').command
if (typeof collectionGateCommand === 'string') {
  const commandBody =
    existsSync(collectionGateCommand) === true ? readFileSync(collectionGateCommand, 'utf8') : ''
  ok({
    condition:
      commandBody.includes('packages/@overeng/utils-dev/src/check-baseline-test-collection.ts') &&
      commandBody.includes('--prebuild-only') === false,
    name: 'final collection aggregation never substitutes the build-only phase for its verdict',
    detail: collectionGateCommand,
  })
}
// `genie:check` prevents a stale graph from proving itself. It is the freshness barrier for
// repository-root Buck tasks. `mr:apply` stays outside the check aggregates.
const buck2TestAuthority = JSON.parse(readFileSync(`${root}/buck2-test-authority.json`, 'utf8'))
if (buck2TestAuthority.schemaVersion !== 2 || Array.isArray(buck2TestAuthority.lanes) === false) {
  throw new Error('buck2-test-authority.json does not match schemaVersion 2')
}
for (const lane of buck2TestAuthority.lanes) {
  if (
    typeof lane.taskName !== 'string' ||
    typeof lane.sourceOwners !== 'object' ||
    lane.sourceOwners === null ||
    Array.isArray(lane.sourceOwners) === true
  ) {
    throw new Error('buck2-test-authority.json contains a malformed lane')
  }
}
const buck2TestLaneTaskNames = buck2TestAuthority.lanes.map(({ taskName }) => taskName)
const buck2UnboundedTaskNames = buck2TestAuthority.lanes.flatMap(({ unboundedTaskName }) =>
  unboundedTaskName === undefined ? [] : [unboundedTaskName],
)
// External source owners in browser/live/empirical families retain their
// dedicated full-shell jobs, not an execution slot in the unit aggregate.
const buck2ExternalOwnerTaskNames = [
  ...new Set(buck2TestAuthority.lanes.flatMap(({ sourceOwners }) => Object.values(sourceOwners))),
].filter((name) => ciUnitTest === false || unitExcludesTask(name) === false)
for (const name of [...buck2UnboundedTaskNames, ...buck2ExternalOwnerTaskNames]) {
  ok({
    condition: tasks.has(name),
    name: `${name} exists as a source-side test owner`,
  })
}
const standaloneBuckTaskNames = [
  'buck2:editor:authority',
  'buck2:editor:publish',
  'buck2:editor:check',
  ...(ciUnitTest === true
    ? []
    : [
        'buck2:editor:publish:restate-effect',
        'buck2:editor:publish:otel-contract',
        'buck2:editor:publish:playwright',
      ]),
  'buck2:editor:publish:test',
  'buck2:nix-bridge:check',
  'nix:buck2-artifact-import:check',
  'nix:javascript-product-import:check',
  'nix:flake:eval',
  'lint:check',
  'lint:check:format',
  'lint:check:genie:coverage',
  'lint:check:oxlint',
  'test:buck2:unit',
  ...buck2TestLaneTaskNames,
  ...buck2ExternalOwnerTaskNames,
]
for (const name of standaloneBuckTaskNames) {
  ok({
    condition: reaches({ start: name, target: 'mr:apply' }) === false,
    name: `${name} remains standalone`,
  })
  ok({
    condition: reaches({ start: name, target: 'genie:check' }),
    name: `${name} waits for source-side generation freshness`,
  })
}
for (const name of [
  'buck2:providers:check',
  'buck2:quick',
  'buck2:all',
  'buck2:nix-bridge:check',
  'buck2:editor:bootstrap',
]) {
  ok({
    condition: reaches({ start: name, target: 'mr:apply' }) === false,
    name: `${name} remains standalone`,
  })
}
ok({
  condition:
    reaches({ start: 'buck2:editor:bootstrap', target: 'mr:setup' }) === false &&
    reaches({ start: 'buck2:editor:bootstrap', target: 'genie:check' }) === false,
  name: 'editor bootstrap reads committed standalone dependencies without mutating projections',
})

// Aggregate-only aliases preserve per-package publication, admitted after their
// own previous execution. Only shared harness scripts use the harness publisher.
const sourceTestAggregate = 'test:run'
const sourceTestExtraSuites = [
  'devenv-modules:test',
  'genie:buck2:test',
  'buck2:rust:generators:test',
]
const sourceTestChainPrefix = `${sourceTestAggregate}:chain:`
const chainExecutionPattern = /^test:run:chain:(\d+):/
const sourceTestTasks = [...dependencies.keys()].filter((name) => chainExecutionPattern.test(name))
const directSourceTestTasks = sourceTestTasks.map((name) =>
  name.replace(chainExecutionPattern, 'test:'),
)
const scheduling = JSON.parse(
  readFileSync(`${root}/genie/ci-workflow/test-scheduling.json`, 'utf8'),
)
const chainIds = new Set(
  sourceTestTasks.map((name) => Number(chainExecutionPattern.exec(name)?.[1])),
)
ok({
  condition:
    Number.isInteger(scheduling.workers) &&
    scheduling.workers > 0 &&
    chainIds.size <= scheduling.workers &&
    [...chainIds].every((index) => index >= 0 && index < scheduling.workers),
  name: 'source execution chains respect the declared worker count',
})
const platformSuites = JSON.parse(
  readFileSync(`${root}/genie/ci-workflow/test-platforms.json`, 'utf8'),
)
const darwinTasks = new Set(platformSuites.darwin.map(({ task }) => task))
const sourceTaskSelected = (name) =>
  process.env.EFFECT_UTILS_TEST_PLATFORM !== 'darwin' || darwinTasks.has(name)
const allDirectSourceTestTasks = [
  ...new Set([...directSourceTestTasks, ...buck2UnboundedTaskNames]),
]
const bootstrapPackagePaths = [
  '.',
  'packages/@overeng/otel-contract',
  'packages/@overeng/schema-codegen',
  'packages/@overeng/schema-codegen-swift',
]
ok({
  condition: sourceTestTasks.length > 0,
  name: `${sourceTestAggregate} schedules source test tasks through independent chains`,
})
for (const name of buck2UnboundedTaskNames) {
  ok({
    condition: directSourceTestTasks.includes(name) === sourceTaskSelected(name),
    name: `${sourceTestAggregate} matches the declared platform scope for ${name}`,
  })
}
ok({
  condition: dependencies
    .get('test:notion-cli:unbounded')
    ?.has('buck2:editor:publish:test:notion-cli:unbounded'),
  name: 'test:notion-cli:unbounded waits for its request-scoped publisher',
})
for (const name of allDirectSourceTestTasks) {
  ok({
    condition: tasks.has(name),
    name: `${name} remains independently addressable`,
  })
  ok({
    condition: [...(dependencies.get(name) ?? [])].every(
      (dependency) => dependency.startsWith(sourceTestChainPrefix) === false,
    ),
    name: `${name} never pulls an aggregate chain into direct execution`,
  })
}
for (const name of sourceTestTasks) {
  const chainIndex = Number(chainExecutionPattern.exec(name)?.[1])
  const predecessors = [...(dependencies.get(name) ?? [])].filter((dependency) =>
    dependency.startsWith(sourceTestChainPrefix),
  )
  ok({
    condition:
      predecessors.length <= 1 &&
      predecessors.every(
        (dependency) => Number(chainExecutionPattern.exec(dependency)?.[1]) === chainIndex,
      ) &&
      reaches({ start: sourceTestAggregate, target: name }),
    name: `${name} advances only its own chain and remains in aggregate coverage`,
  })
  const installerName = name.replace(sourceTestChainPrefix, 'test:run:install:')
  const installerDependencies = [...(dependencies.get(installerName) ?? [])]
  const packagePublisher = `buck2:editor:publish:${name.replace(chainExecutionPattern, 'test:')}`
  ok({
    condition:
      tasks.has(installerName) === true &&
      dependencies.get(name)?.has(installerName) === true &&
      dependencies.get(name)?.has(packagePublisher) === false &&
      installerDependencies.includes('genie:check') === true &&
      predecessors.every((previous) => installerDependencies.includes(previous)) === true &&
      installerDependencies.length === predecessors.length + 1,
    name: `${name} admits only its scoped installer after its own predecessor`,
  })
  const installerCommand = tasks.get(installerName)?.command
  const packageCommand = tasks.get(packagePublisher)?.command
  if (typeof installerCommand === 'string' && typeof packageCommand === 'string') {
    ok({
      condition:
        existsSync(installerCommand) === true &&
        existsSync(packageCommand) === true &&
        readFileSync(installerCommand, 'utf8') === readFileSync(packageCommand, 'utf8'),
      name: `${installerName} preserves its standalone publisher's exact bounded command`,
    })
  }
}
for (const name of sourceTestTasks) {
  const isTail = sourceTestTasks.every((other) => dependencies.get(other)?.has(name) !== true)
  ok({
    condition: testRunDependencies.includes(name) === isTail,
    name: `${name} is awaited directly exactly when it is a chain tail`,
  })
}
const packagePublisherContracts = Object.fromEntries(
  [
    ...allDirectSourceTestTasks.map((name) => ({
      consumer: name,
      packagePath: tasks.get(name)?.cwd,
    })),
    ...buck2TestAuthority.lanes
      .filter(({ unboundedTaskName }) => unboundedTaskName === undefined)
      .map(({ taskName, packagePath }) => ({ consumer: taskName, packagePath })),
  ].map(({ consumer, packagePath }) => [
    `buck2:editor:publish:${consumer}`,
    {
      consumers: [consumer],
      packagePaths: [...new Set([...bootstrapPackagePaths, packagePath])],
    },
  ]),
)

const scopedPublisherContracts = {
  ...(ciUnitTest === true
    ? {}
    : {
        'buck2:editor:publish:restate-effect': {
          consumers: ['test:restate-integration'],
          packagePaths: ['packages/@overeng/restate-effect'],
        },
        'buck2:editor:publish:otel-contract': {
          consumers: ['weaver:live-check'],
          packagePaths: ['packages/@overeng/otel-contract'],
        },
        'buck2:editor:publish:playwright': {
          consumers: ['test:pw:meters', 'test:pw:tui-react', 'test:pw:utils'],
          packagePaths: [
            'packages/@overeng/meters',
            'packages/@overeng/tui-react',
            'packages/@overeng/utils',
          ],
        },
      }),
  'buck2:editor:publish:test': {
    // check:all's observability profile names the test publisher among its prerequisites.
    consumers: [
      // Execution chains use their own ordered package-scoped installer aliases.
      ...sourceTestExtraSuites,
      ...(ciUnitTest === true ? [] : ['otel:profile:genie-check', 'otel:verify:genie-check']),
    ],
    packagePaths: [
      ...bootstrapPackagePaths,
      ...(sourceTaskSelected('buck2:rust:generators:test') === true
        ? ['packages/@overeng/effect-rust']
        : []),
      ...(sourceTaskSelected('devenv-modules:test') === true ? ['packages/@overeng/genie'] : []),
      ...(process.env.EFFECT_UTILS_TEST_PLATFORM !== 'darwin' ||
      platformSuites.moduleScripts.darwin.some(({ script }) =>
        ['deploy-task-e2e.test.sh', 'workflow-report-task-e2e.test.sh'].includes(script),
      ) === true
        ? ['packages/@overeng/ci-tools']
        : []),
    ],
  },
  ...packagePublisherContracts,
}
for (const [publisher, { consumers, packagePaths }] of Object.entries(scopedPublisherContracts)) {
  const publisherDependencies = [...(dependencies.get(publisher) ?? [])]
  ok({
    condition: publisherDependencies.length === 1 && publisherDependencies[0] === 'genie:check',
    name: `${publisher} waits directly and only for standalone generator freshness`,
  })
  const publisherTask = requireTask(publisher)
  const command = publisherTask.command
  ok({
    condition: publisherTask.hasExec === true || typeof command === 'string',
    name: `${publisher} declares an executable publisher`,
  })
  if (typeof command === 'string') {
    const commandBody = existsSync(command) === true ? readFileSync(command, 'utf8') : ''
    ok({
      condition:
        command.includes(publisher.replaceAll(':', '-')) &&
        JSON.stringify(
          JSON.parse(commandBody.match(/--packages\s+'(\[[^\n]*?\])'/u)?.[1] ?? '[]').toSorted(),
        ) === JSON.stringify([...new Set(packagePaths)].toSorted()),
      name: `${publisher} has its distinct trace identity and explicit canonical package scope`,
      detail: command,
    })
  }
  const actualConsumers = [...dependencies]
    .filter(([, taskDependencies]) => taskDependencies.has(publisher))
    .map(([name]) => name)
    .toSorted((a, b) => a.localeCompare(b))
  ok({
    condition:
      JSON.stringify(actualConsumers) ===
      JSON.stringify(consumers.toSorted((a, b) => a.localeCompare(b))),
    name: `${publisher} is coalesced across exactly its intended consumers`,
    detail: `expected ${consumers.join(', ')}, received ${actualConsumers.join(', ')}`,
  })
}
const fullPublisherTask = requireTask('buck2:editor:publish:all')
const fullPublisherCommand = fullPublisherTask.command
ok({
  condition: fullPublisherTask.hasExec === true || typeof fullPublisherCommand === 'string',
  name: 'whole-workspace editor publication declares an executable fallback',
})
if (typeof fullPublisherCommand === 'string') {
  const fullPublisherCommandBody =
    existsSync(fullPublisherCommand) === true ? readFileSync(fullPublisherCommand, 'utf8') : ''
  ok({
    condition:
      fullPublisherCommand.includes('buck2-editor-publish') &&
      fullPublisherCommandBody.includes('--packages') === false,
    name: 'whole-workspace editor publication retains its unscoped fallback',
    detail: fullPublisherCommand,
  })
}
if (ciUnitTest === false) {
  ok({
    condition:
      [...(dependencies.get('test:pw:tui-react') ?? [])].join('\n') ===
      [...(dependencies.get('test:pw:utils') ?? [])].join('\n'),
    name: 'both Playwright lanes depend on one canonical union publisher',
  })
}

// Distinct package views can still share one state root (all @overeng packages
// use packages/.editor-view). Unordered publishers need the same bounded flock admission.
const editorPublishers = [...dependencies.keys()].filter(
  (name) =>
    name === 'buck2:editor:bootstrap' ||
    name === 'content-address:contract:prepare' ||
    name === 'buck2:editor:publish' ||
    name.startsWith('buck2:editor:publish:'),
)
const closures = new Map()
const closureOf = (start) => {
  const cached = closures.get(start)
  if (cached !== undefined) return cached
  const seen = new Set()
  const visit = (name) => {
    if (seen.has(name) === true) return
    seen.add(name)
    for (const dependency of dependencies.get(name) ?? []) visit(dependency)
  }
  visit(start)
  closures.set(start, seen)
  return seen
}
const publisherStateRoots = new Map()
const publisherAdmissionLocks = new Map()
const batchWorkerCount = Number(
  readFileSync(`${root}/packages/@overeng/buck2-tools/src/editor-view.ts`, 'utf8').match(
    /export const editorViewPublicationWorkers = (\d+)/u,
  )?.[1],
)
const measuredPublicationEstimates = Object.values(scheduling.editorViewSeconds)
ok({
  condition:
    Number.isInteger(batchWorkerCount) &&
    batchWorkerCount > 0 &&
    measuredPublicationEstimates.length > 0 &&
    measuredPublicationEstimates.every((seconds) => Number.isInteger(seconds) && seconds > 0),
  name: 'Storybook play-test publication budget has positive measured seconds and the real batch worker count',
})
const fallbackPublicationSeconds = Math.max(...measuredPublicationEstimates)
for (const name of editorPublishers) {
  const command = tasks.get(name)?.command
  const body =
    typeof command === 'string' && existsSync(command) === true ? readFileSync(command, 'utf8') : ''
  const packages = JSON.parse(body.match(/--packages\s+'(\[[^\n]*?\])'/u)?.[1] ?? '[]')
  const actualDeadline = body.match(/editor-view-supervisor\.py" (\d+|none) 5/u)?.[1]
  const bootstrapReceipt = ciUnitTest === true && name === 'buck2:editor:bootstrap'
  ok({
    condition: body.includes('scripts/editor-view-receipt.py') === bootstrapReceipt,
    name: `${name} uses receipts only for CI bootstrap reuse`,
  })
  if (bootstrapReceipt === true) {
    ok({
      condition:
        body.includes('"$1" "$root" bootstrap') === true &&
        body.includes('if receipt check; then exit 0; fi') === true &&
        body.indexOf('if receipt check;') < body.indexOf('editor-view-supervisor.py') &&
        body.includes('receipt begin || true') === true &&
        body.includes('if [ "$status" -eq 0 ]; then receipt write || true; fi') === true,
      name: 'CI bootstrap reuses proven inputs before admission and issues receipts only after success',
    })
  }
  if (name === 'buck2:editor:publish:batch:storybook:test') {
    const budget = JSON.parse(body.match(/# editor-view-batch-budget: ([^\n]+)/u)?.[1] ?? 'null')
    const missingConsumers = packages.filter(
      (path) => scheduling.editorViewSeconds[path] === undefined,
    )
    const totalEstimateSeconds = packages.reduce(
      (sum, path) => sum + (scheduling.editorViewSeconds[path] ?? fallbackPublicationSeconds),
      0,
    )
    // Reviewed dev5 IO envelope: 4x preparation headroom, 120s build/authority,
    // and a hard 1200s ceiling. Changes to that policy need an explicit guard update.
    const expectedDeadline = Math.ceil(totalEstimateSeconds / batchWorkerCount) * 4 + 120
    ok({
      condition:
        budget !== null &&
        budget.workers === batchWorkerCount &&
        budget.headroom === 4 &&
        budget.buildAuthoritySeconds === 120 &&
        budget.maximumSeconds === 1200 &&
        budget.fallbackSeconds === fallbackPublicationSeconds &&
        budget.totalEstimateSeconds === totalEstimateSeconds &&
        budget.deadlineSeconds === expectedDeadline &&
        Number(actualDeadline) === expectedDeadline &&
        actualDeadline <= 1200,
      name: `${name} retains its derived ${expectedDeadline}s deadline (maximum 1200s)`,
    })
    ok({
      condition:
        JSON.stringify(budget.missingConsumers.toSorted()) ===
        JSON.stringify(missingConsumers.toSorted()),
      name: `${name} explicitly reports ${fallbackPublicationSeconds}s max-measured fallback consumers: ${missingConsumers.join(', ') || '(none)'}`,
    })
  } else if (name.startsWith('buck2:editor:publish:batch:') === true) {
    ok({
      condition:
        actualDeadline === 'none' && body.includes('# editor-view-batch-budget:') === false,
      name: `${name} has no total publication deadline or unused budget metadata`,
    })
  } else if (/editor-view-authority\.ts"\s+bootstrap\s/u.test(body) === true) {
    const expectedDeadline = 300 * (1 + packages.length)
    ok({
      condition: Number(actualDeadline) === expectedDeadline,
      name: `${name} reserves 300s startup plus 300s per bootstrap package (${expectedDeadline}s)`,
    })
  } else if (
    name === 'buck2:editor:publish:standalone-staging' ||
    name === 'buck2:editor:publish:standalone-staging:quick'
  ) {
    ok({
      condition:
        actualDeadline === '600' &&
        packages.length === 1 &&
        packages[0] === 'packages/@overeng/genie' &&
        /editor-view-authority\.ts"\s+publish\s/u.test(body) === true,
      name: `${name} reserves 300s preparation plus 300s payload for its single Genie view`,
    })
  } else if (name === 'buck2:editor:publish:test:megarepo:unbounded') {
    ok({
      condition:
        actualDeadline === '600' &&
        packages.includes('packages/@overeng/megarepo') &&
        /editor-view-authority\.ts"\s+publish\s/u.test(body) === true,
      name: `${name} reserves 300s preparation plus 300s payload for the cold megarepo view`,
    })
  } else {
    ok({
      condition: actualDeadline === '300',
      name: `${name} retains the 300s scoped publication cap`,
    })
  }
  publisherStateRoots.set(
    name,
    packages.map((path) =>
      path === '.' ? '.editor-view' : posix.join(path, '..', '..', '.editor-view'),
    ),
  )
  publisherAdmissionLocks.set(
    name,
    /editor-view-supervisor\.py" (?:\d+|none) 5\s+\\\s+--lock "\$root\/\.devenv\/editor-view-publication\.lock"/u.test(
      body,
    ),
  )
}
const unorderedPublishers = []
const unbatchedConsumerFanouts = []
for (const entrypoint of dependencies.keys()) {
  const scheduled = editorPublishers.filter((publisher) => closureOf(entrypoint).has(publisher))
  for (const [index, left] of scheduled.entries())
    for (const right of scheduled.slice(index + 1)) {
      const unordered = closureOf(left).has(right) === false && closureOf(right).has(left) === false
      const sharedRoot =
        publisherStateRoots.get(left).length === 0 ||
        publisherStateRoots.get(right).length === 0 ||
        publisherStateRoots
          .get(left)
          .some((path) => publisherStateRoots.get(right).includes(path)) === true
      if (unordered === true && sharedRoot === true) {
        const pair = `${entrypoint}: ${left} || ${right}`
        if (
          publisherAdmissionLocks.get(left) !== true ||
          publisherAdmissionLocks.get(right) !== true
        )
          unorderedPublishers.push(pair)
        if (
          left.startsWith('buck2:editor:publish:consumer:') === true &&
          right.startsWith('buck2:editor:publish:consumer:') === true
        )
          unbatchedConsumerFanouts.push(pair)
      }
    }
}
for (const name of dependencies.keys()) {
  if (name === 'buck2:editor:publish:all') continue
  ok({
    condition: reaches({ start: name, target: 'buck2:editor:publish:all' }) === false,
    name: `${name} never schedules the manual full-workspace publisher`,
  })
}
ok({
  condition: unorderedPublishers.length === 0,
  name: 'co-scheduled publishers sharing state roots have an ordering edge or bounded flock admission',
  detail: unorderedPublishers.join('; '),
})
ok({
  condition: unbatchedConsumerFanouts.length === 0,
  name: 'no aggregate concurrently fans out individual consumer publishers sharing a state root',
  detail: unbatchedConsumerFanouts.join('; '),
})

const commandBody = (name) => {
  const command = requireTask(name).command
  return typeof command === 'string' && existsSync(command) === true
    ? readFileSync(command, 'utf8')
    : command
}
const consumerAggregateContracts = [
  { name: 'storybook:build' },
  { name: 'storybook:test' },
  { name: 'netlify:stage', scope: 'netlify', buildPrefix: 'storybook:build' },
  { name: 'netlify:deploy', scope: 'netlify', buildPrefix: 'storybook:build' },
  { name: 'test:notion-integration' },
]
for (const { name, scope = name, buildPrefix } of ciUnitTest === true
  ? []
  : consumerAggregateContracts) {
  const publisher = `buck2:editor:publish:batch:${scope}`
  const standaloneTasks = [...tasks.keys()].filter(
    (task) =>
      task.startsWith(`${name}:`) &&
      task.slice(name.length + 1).includes(':') === false &&
      // The provider-free shell regression is not a package consumer.
      task !== 'test:notion-integration:ci-skip',
  )
  const expectedPaths = standaloneTasks.map(
    (task) =>
      requireTask(
        buildPrefix === undefined ? task : `${buildPrefix}:${task.slice(name.length + 1)}`,
      ).cwd,
  )
  ok({
    condition:
      standaloneTasks.length > 1 && expectedPaths.every((path) => typeof path === 'string'),
    name: `${name} has an explicit multi-consumer aggregate scope`,
  })
  const batchBody = commandBody(publisher)
  ok({
    condition:
      typeof batchBody === 'string' &&
      JSON.stringify(
        JSON.parse(batchBody.match(/--packages\s+'(\[[^\n]*?\])'/u)?.[1] ?? '[]').toSorted(),
      ) === JSON.stringify([...new Set(expectedPaths)].toSorted()) &&
      [...(dependencies.get(publisher) ?? [])].join('\n') === 'genie:check' &&
      publisherAdmissionLocks.get(publisher) === true,
    name: `${name} publishes exactly its selected consumers in one bounded batch`,
  })
  const scheduledPublishers = editorPublishers.filter((task) => closureOf(name).has(task))
  ok({
    condition:
      scheduledPublishers
        .filter((task) => task.startsWith('buck2:editor:publish:batch:'))
        .join('\n') === publisher &&
      scheduledPublishers.some((task) => task.startsWith('buck2:editor:publish:consumer:')) ===
        false,
    name: `${name} never fans out individual consumer installers sharing a state root`,
    detail: scheduledPublishers.join(', '),
  })
  for (const standalone of standaloneTasks) {
    const packageName = standalone.slice(name.length + 1)
    const executionAlias = `${name}:aggregate:${packageName}`
    const originalBuild = buildPrefix === undefined ? standalone : `${buildPrefix}:${packageName}`
    const buildAlias =
      buildPrefix === undefined ? executionAlias : `${name}:aggregate-build:${packageName}`
    const consumer = `buck2:editor:publish:consumer:${posix.basename(requireTask(originalBuild).cwd)}`
    for (const [alias, original] of [
      [executionAlias, standalone],
      ...(buildPrefix === undefined ? [] : [[buildAlias, originalBuild]]),
    ]) {
      ok({
        condition:
          commandBody(alias) === commandBody(original) &&
          requireTask(alias).cwd === requireTask(original).cwd &&
          closureOf(name).has(alias) === true,
        name: `${alias} reuses the final standalone command and cwd`,
      })
    }
    const expectedDependencies = [...(dependencies.get(originalBuild) ?? [])].map((dependency) =>
      dependency === consumer ? publisher : dependency,
    )
    ok({
      condition:
        JSON.stringify([...(dependencies.get(buildAlias) ?? [])].toSorted()) ===
          JSON.stringify(expectedDependencies.toSorted()) &&
        closureOf(standalone).has(consumer) === true &&
        closureOf(standalone).has(publisher) === false,
      name: `${standalone} stays single-consumer while its aggregate alias replaces only installation`,
    })
  }
}

ok({
  condition:
    reaches({
      start: 'buck2:typescript:materialize-dist',
      target: 'buck2:editor:materialize',
    }) === true,
  name: 'dist publication retains the explicit ordered editor materialization barrier',
})
ok({
  condition: reaches({ start: 'genie:check', target: 'genie:run' }) === false,
  name: 'standalone generation freshness never invokes the projection producer',
})

const source = readFileSync(`${root}/devenv.nix`, 'utf8')
const taskSource = (name) => {
  const start = source.indexOf(`  tasks."${name}" = {`)
  ok({ condition: start !== -1, name: `devenv.nix contains ${name}` })
  const end = source.indexOf('\n  tasks."', start + 1)
  return source.slice(start, end === -1 ? source.length : end)
}
const hostCacheInputs =
  taskSource('buck2:cache-posture:test').split('execIfModified = [')[1]?.split('];')[0] ?? ''
for (const input of [
  'packages/@overeng/buck2-tools/src/bun-test-runner.ts',
  'packages/@overeng/buck2-tools/src/bun-test-preload.ts',
  'packages/@overeng/buck2-tools/src/bun-test-timeout.ts',
  'scripts/buck2-gate-isolation.integration.test.ts',
  'scripts/buck2-gate-isolation.unit.test.ts',
]) {
  ok({
    condition: hostCacheInputs.includes(JSON.stringify(input)),
    name: `host cache posture watches transitive guard source: ${input}`,
  })
}
const teardownTask = 'buck2:gate-teardown:test'
const teardownSource = taskSource(teardownTask)
for (const input of [
  'scripts/buck2-gate-teardown.integration.test.ts',
  'packages/@overeng/buck2-tools/src/bun-test-runner.ts',
  'packages/@overeng/buck2-tools/src/bun-test-preload.ts',
  'packages/@overeng/buck2-tools/src/bun-test-timeout.ts',
]) {
  ok({
    condition: teardownSource.split('execIfModified = [')[1]?.includes(JSON.stringify(input)),
    name: `standalone gate teardown watches guard source: ${input}`,
  })
}
ok({
  condition:
    reaches({ start: 'check:quick', target: teardownTask }) === false &&
    reaches({ start: 'check:all', target: teardownTask }),
  name: 'real gate expiry has full-check coverage outside quick admission',
})
ok({
  condition:
    teardownSource.includes('./scripts/buck2-gate-teardown.integration.test.ts') &&
    teardownSource.includes('"scripts/buck2-gate-teardown.integration.test.ts"') &&
    readFileSync(`${root}/scripts/buck2-entrypoint.integration.test.ts`, 'utf8').includes(
      'buck2-gate-teardown.integration.test.ts',
    ) === false,
  name: 'real gate expiry runs only through its standalone declared task',
})
ok({
  condition: taskSource('genie:editor-view-closure:check').includes(
    '${repoPackages.genie-bootstrap-closure-check}/bin/genie-bootstrap-closure-check',
  ),
  name: 'generator closure checking uses the self-contained product without editor dependencies',
})

ok({
  condition: taskSource('test:buck2:unit').includes('prebuildCollection = true;'),
  name: 'bounded aggregate declares early collection prebuild even without command metadata',
})
const collectionGateSource = readFileSync(
  `${root}/packages/@overeng/utils-dev/src/check-baseline-test-collection.ts`,
  'utf8',
)
const prebuildBranchOffset = collectionGateSource.indexOf(
  "if (process.argv.includes('--prebuild-only') === true)",
)
ok({
  condition:
    prebuildBranchOffset !== -1 &&
    prebuildBranchOffset < collectionGateSource.indexOf('const sourceTasksPath =') &&
    prebuildBranchOffset < collectionGateSource.indexOf('const testFiles =') &&
    collectionGateSource.includes(
      'const buildPlan = collectionBuildPlan({ lanes: selectedLanes })',
    ) &&
    collectionGateSource.indexOf('const selectedLanes = selectTestLanes(') < prebuildBranchOffset &&
    collectionGateSource.includes('ownershipForFile({ file, lanes })') &&
    collectionGateSource.includes('const collectionBuildError = await') &&
    collectionGateSource.includes('const built = await buildCollectionArtifacts()'),
  name: 'prebuild shares the final current-input plan without reading or caching source verdicts',
})

const editorMaterializeSource = taskSource('buck2:editor:materialize')
const orderedMaterializationSteps = [
  'devenv tasks run buck2:editor:bootstrap --mode single',
  'devenv tasks run genie:run --mode single',
  'devenv tasks run genie:check --mode single',
  'devenv tasks run buck2:editor:publish:generators --mode single',
]
const orderedMaterializationOffsets = orderedMaterializationSteps.map((step) =>
  editorMaterializeSource.indexOf(step),
)
ok({
  condition: orderedMaterializationOffsets.every(
    (offset, index) =>
      offset !== -1 && (index === 0 || offset > orderedMaterializationOffsets[index - 1]),
  ),
  name: 'editor materialization runs bootstrap, generation, freshness, and publication in order',
})

const materializerSource = taskSource(materializer)
const typescriptAuthorityRuntimePath = 'genie/buck2/typescript-authority-runtime.ts'
const typescriptAuthorityRuntimeSource = readFileSync(
  `${root}/${typescriptAuthorityRuntimePath}`,
  'utf8',
)
ok({
  condition:
    materializerSource.includes(typescriptAuthorityRuntimePath) === true &&
    materializerSource.includes('materialize-dist "$root"') === true &&
    materializerSource.includes('WORKSPACE_ROOT="$root"') === true,
  name: 'materializer dispatches the registry-backed TypeScript authority runtime',
})
ok({
  condition:
    typescriptAuthorityRuntimeSource.includes('authoritativeBuck2TypeScriptDeclarations') ===
      true &&
    typescriptAuthorityRuntimeSource.includes('admissions.map(') === true &&
    typescriptAuthorityRuntimeSource.includes("'materialize-one'") === true &&
    typescriptAuthorityRuntimeSource.includes('scripts/typescript-materialize-dist.sh') === false &&
    typescriptAuthorityRuntimeSource.includes('packages/@overeng/tui-core') === false &&
    typescriptAuthorityRuntimeSource.includes('packages/@overeng/tui-react') === false,
  name: 'TypeScript authority runtime derives publication from the declaration registry',
})
ok({
  condition:
    source.includes('typescriptPublicationRootPredicate =') === true &&
    source.includes('--workspace-root "$root"') === true &&
    source.includes('--buck2 "$BUCK2_BIN"') === true &&
    materializerSource.includes('requires a standalone Buck root') === true &&
    materializerSource.includes('WORKSPACE_ROOT="$root"') === true &&
    materializerSource.includes('.megarepo/bin/') === false &&
    materializerSource.includes('TYPESCRIPT_DIST_MODE=') === false &&
    materializerSource.includes('TSGO_BIN=') === false,
  name: 'materializer publishes only from the standalone root',
})

const editorViewHelper = source.slice(
  source.indexOf('  editorViewExec ='),
  source.indexOf('\nin\n{', source.indexOf('  editorViewExec =')),
)
for (const term of ['--isolation-dir', 'buck-out']) {
  ok({
    condition: editorViewHelper.includes(term) === false,
    name: `whole-workspace editor publisher has no ${term} lifecycle`,
  })
}
ok({
  condition: /\bbuck2[^\n]*\bkill\b/.test(editorViewHelper) === false,
  name: 'whole-workspace editor publisher never kills the shared Buck daemon',
})
ok({
  condition:
    editorViewHelper.includes('deadlineSeconds ? 300') &&
    /deadlineSeconds\s*\?\s*\(?\s*if mode == "bootstrap" && packagePaths != null then\s+300 \* \(1 \+ builtins\.length packagePaths\)\s+else\s+300\s*\)?,/u.test(
      editorViewHelper,
    ) &&
    editorViewHelper.includes(
      'if deadlineSeconds == null then "none" else toString deadlineSeconds',
    ) &&
    editorViewHelper.includes('lib.optionalString (deadlineSeconds != null)') &&
    source.includes(
      'if group.name == "storybook:test" then editorViewBatchBudget packagePaths else null;',
    ) &&
    source.includes(
      'deadlineSeconds = if publicationBudget == null then null else publicationBudget.deadlineSeconds;',
    ) &&
    source.includes('deadlineSeconds <= editorViewBatchMaximumSeconds') &&
    editorViewHelper.includes('exit "$status"'),
  name: 'publication supervision preserves scoped caps and only budgets the Storybook play-test aggregate',
})

const capabilityPublisherHelper = source.slice(
  source.indexOf('  publishBuckCapabilities ='),
  source.indexOf('  buck2BuildExec ='),
)
ok({
  condition:
    /buck2-capability-publish\.ts/.test(capabilityPublisherHelper) === true &&
    /--buck2 "\$BUCK2_BIN" >&2/.test(capabilityPublisherHelper) === true,
  name: 'capability preparation keeps shell command stdout free of publication diagnostics',
})

const buckProviderCheckSource = taskSource('buck2:providers:check')
const buckQuickSource = taskSource('buck2:quick')
const buckAllSource = taskSource('buck2:all')
const producerOverlapSource = taskSource('check:buck2-producer-overlap')
ok({
  condition:
    source.includes('buck2AggregateExec = config.effectUtils.buck2.aggregateExec;') === true &&
    buckProviderCheckSource.includes('audit providers') === true &&
    buckProviderCheckSource.includes('typescript-authority-runtime.ts') === false &&
    /buck2AggregateExec "buck2:quick" \[\s*"build"\s*"\/\/:quick"\s*\]/.test(buckQuickSource) ===
      true &&
    /buck2AggregateExec "buck2:all" \[\s*"build"\s*"\/\/:all"\s*\]/.test(buckAllSource) === true &&
    buckQuickSource.includes('--local-only') === false &&
    buckAllSource.includes('--local-only') === false,
  name: 'Buck check tasks separate provider audit from standalone cache-enabled aggregates',
})
ok({
  condition:
    producerOverlapSource.includes('genie/buck2/producer-overlap.ts') === true &&
    producerOverlapSource.includes('task-config-devenv-config-task-config') === true,
  name: 'producer overlap guard reads the evaluated task registry',
})
const buckToolchainSource = readFileSync(`${root}/buck2/toolchains/BUCK`, 'utf8')
ok({
  condition:
    buckToolchainSource.includes('bun_toolchain(') === true &&
    buckToolchainSource.includes('name = "archive_tool"') === true,
  name: 'Buck toolchains live in the buck2/toolchains package',
})
const configuredToolchainSource = readFileSync(`${root}/buck2/toolchains/configured.bzl`, 'utf8')
ok({
  condition:
    buckToolchainSource.includes('load("@capabilities//:defs.bzl"') === true &&
    configuredToolchainSource.includes('load("@capabilities//:defs.bzl"') === true,
  name: 'capability Starlark loads use external-cell import syntax',
})
ok({
  condition: existsSync(`${root}/toolchains`) === false,
  name: 'no legacy top-level toolchains directory remains',
})

console.log(`1..${testCount}`)
