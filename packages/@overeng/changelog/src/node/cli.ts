import { pathToFileURL } from 'node:url'

import { NodeServices } from '@effect/platform-node'
import { Console, Effect, Option, Schema } from 'effect'
import { CliConfig, type CliError, Command, Flag, GlobalFlag } from 'effect/cli'
import * as FileSystem from 'effect/FileSystem'
import * as Path from 'effect/Path'
import type { PlatformError } from 'effect/PlatformError'

import type { ChangelogCompileError } from '../compiler.ts'
import { CHANGELOG_MANIFEST_FILENAME, manifestJsonSchema } from '../contract.ts'
import { checkChangelog, type ChangelogCheckError, type ChangelogGitError } from './check.ts'
import type { ChangelogConfig } from './config.ts'
import { buildChangelog } from './load.ts'

/** An executable config module could not be imported or did not export its configuration. */
export class ChangelogConfigError extends Schema.TaggedError<ChangelogConfigError>()(
  'ChangelogConfigError',
  { message: Schema.String, file: Schema.String },
) {}

/**
 * Loads a trusted executable module, not JSON. Export `changelogConfig` (preferred),
 * `config`, or a default `ChangelogConfig`. Relative --config paths resolve from cwd;
 * the configuration's root must be absolute, as required by the loader.
 */
export const loadCliConfig = Effect.fn('changelog.cli.loadConfig')(function* (file: string) {
  const path = yield* Path.Path
  const absolute = path.resolve(file)
  const module = yield* Effect.tryPromise({
    /** Config modules are user-selected executable code, just like authored entry modules. */
    try: (): Promise<{
      readonly changelogConfig?: ChangelogConfig<unknown, unknown>
      readonly config?: ChangelogConfig<unknown, unknown>
      readonly default?: ChangelogConfig<unknown, unknown>
    }> =>
      // oxlint-disable-next-line import/no-dynamic-require -- CLI config is selected by path
      import(pathToFileURL(absolute).href),
    catch: (cause) =>
      new ChangelogConfigError({ file: absolute, message: `cannot load config: ${String(cause)}` }),
  })
  const config = module.changelogConfig ?? module.config ?? module.default
  if (
    config === undefined ||
    config === null ||
    typeof config !== 'object' ||
    typeof config.root !== 'string' ||
    path.isAbsolute(config.root) === false ||
    config.contract === undefined ||
    config.contract === null ||
    typeof config.contract.decodeEntrySource !== 'function' ||
    typeof config.contract.encodeManifestJson !== 'function' ||
    Array.isArray(config.sourcePaths) === false ||
    config.screenshots === undefined
  ) {
    return yield* new ChangelogConfigError({
      file: absolute,
      message:
        'export changelogConfig (or config/default) as a ChangelogConfig with an absolute root',
    })
  }
  return config
})

const configFlag = Flag.String('config').pipe(
  Flag.withDescription('Executable module exporting changelogConfig (also accepts config/default)'),
  Flag.withDefault('changelog.config.ts'),
)

const build = Command.make(
  'build',
  {
    config: configFlag,
    version: Flag.String('version').pipe(
      Flag.withDescription('Machine version stamped into the manifest'),
    ),
    out: Flag.String('out').pipe(
      Flag.withDescription('Build directory receiving the manifest and assets'),
    ),
    projection: Flag.String('projection').pipe(
      Flag.withDescription(
        'Named configured projection, or all for the full manifest (required when projections exist)',
      ),
      Flag.optional,
    ),
  },
  Effect.fn('changelog.cli.build')(function* ({ config: file, version, out, projection: name }) {
    const config = yield* loadCliConfig(file)
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const projectionName = Option.getOrUndefined(name)
    const projections = config.projections ?? {}
    if (Object.hasOwn(projections, 'all') === true) {
      return yield* new ChangelogConfigError({
        file,
        message:
          'projection name "all" is reserved for the full manifest; rename the configured projection',
      })
    }
    const projection =
      projectionName === 'all'
        ? 'all'
        : projectionName === undefined || Object.hasOwn(projections, projectionName) === false
          ? undefined
          : projections[projectionName]
    if (projectionName !== undefined && projectionName !== 'all' && projection === undefined) {
      return yield* new ChangelogConfigError({
        file,
        message: `unknown projection ${yield* Schema.encodeEffect(Schema.fromJsonString(Schema.String))(projectionName).pipe(Effect.orDie)}; choose a configured --projection or pass --projection all`,
      })
    }
    const built = yield* buildChangelog({ config, machineVersion: version, projection })
    const directory = path.resolve(out)
    yield* fs.makeDirectory(directory, { recursive: true })
    for (const asset of built.assets) {
      const target = path.resolve(directory, asset.fileName)
      const relative = path.relative(directory, target)
      if (
        relative === '..' ||
        relative.startsWith(`..${path.sep}`) === true ||
        path.isAbsolute(relative) === true
      ) {
        return yield* new ChangelogConfigError({
          file,
          message: `asset escapes output directory: ${asset.fileName}`,
        })
      }
      yield* fs.makeDirectory(path.dirname(target), { recursive: true })
      yield* fs.writeFile(target, asset.bytes)
    }
    const manifest = path.join(directory, CHANGELOG_MANIFEST_FILENAME)
    yield* fs.writeFileString(manifest, built.bytes)
    yield* Console.log(manifest)
  }),
).pipe(
  Command.withDescription('Compile a versioned manifest and its content-hashed screenshot assets'),
)

const schema = Command.make(
  'schema',
  {
    config: configFlag,
    out: Flag.String('out').pipe(Flag.withDescription('JSON Schema output file')),
  },
  Effect.fn('changelog.cli.schema')(function* ({ config: file, out }) {
    const config = yield* loadCliConfig(file)
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const bytes = yield* Effect.try({
      try: () => manifestJsonSchema(config.contract),
      catch: (cause) =>
        new ChangelogConfigError({ file, message: `cannot export schema: ${String(cause)}` }),
    }).pipe(
      Effect.flatMap((jsonSchema) =>
        Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown, { space: 2 }))(jsonSchema).pipe(
          Effect.mapError(
            (cause) =>
              new ChangelogConfigError({ file, message: `cannot export schema: ${String(cause)}` }),
          ),
        ),
      ),
      Effect.map((json) => `${json}\n`),
    )
    const target = path.resolve(out)
    yield* fs.makeDirectory(path.dirname(target), { recursive: true })
    yield* fs.writeFileString(target, bytes)
    yield* Console.log(target)
  }),
).pipe(Command.withDescription('Export the configured published-manifest JSON Schema'))

const check = Command.make(
  'check',
  {
    config: configFlag,
    base: Flag.String('base').pipe(
      Flag.withDescription('Git base ref; checks HEAD plus staged, unstaged and untracked changes'),
    ),
  },
  Effect.fn('changelog.cli.check')(function* ({ config: file, base }) {
    const config = yield* loadCliConfig(file)
    const report = yield* checkChangelog({ config, base })
    yield* Console.log(
      `${report.entries} entries · ${report.screenshots} screenshots · ${report.coverage._tag}`,
    )
  }),
).pipe(
  Command.withDescription(
    'Check authored entries, screenshot freshness and Git coverage against a base ref',
  ),
)

const command = Command.make('changelog').pipe(
  Command.withDescription('Build and enforce a structured product changelog'),
  Command.withSubcommands([build, check, schema]),
)

const runCommand = (args: ReadonlyArray<string>) =>
  Command.runWith(command, { version: '' })(args).pipe(
    /** --version belongs to the build's machine identity, not a global CLI-version action. */
    Effect.provideService(CliConfig.CliConfig, CliConfig.make({ builtIns: [GlobalFlag.Help] })),
    Effect.provide(NodeServices.layer),
  )

/** Expected configuration, compilation, filesystem, Git and argument-parsing failures. */
export type ChangelogCliError =
  | CliError.CliError
  | ChangelogConfigError
  | ChangelogCompileError
  | ChangelogCheckError
  | ChangelogGitError
  | PlatformError

/**
 * Runs explicit arguments (without the executable prefix), including Effect CLI help.
 * Example: `runChangelogCli(['build', '--config', './changelog.config.ts', '--version', 'abc', '--out', 'dist'])`.
 * Failures remain in the Effect error channel; the executable's Node runtime sets a nonzero exit code.
 */
export const runChangelogCli = (
  args: ReadonlyArray<string>,
): Effect.Effect<void, ChangelogCliError> => runCommand(args)
