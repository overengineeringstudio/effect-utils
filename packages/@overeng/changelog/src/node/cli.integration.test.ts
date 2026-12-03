import { NodeServices } from '@effect/platform-node'
import { describe, expect, it } from '@effect/vitest'
import { Effect, Schema, Stream } from 'effect'
import * as FileSystem from 'effect/FileSystem'
import * as ChildProcess from 'effect/process/ChildProcess'

import {
  CHANGELOG_MANIFEST_FILENAME,
  makeChangelogContract,
  NonEmptyTrimmedString,
} from '../contract.ts'
import { loadCliConfig, runChangelogCli } from './cli.ts'

const contract = makeChangelogContract({
  product: 'cli-test',
  text: NonEmptyTrimmedString,
  fields: {},
})
const contractModule = new URL('../contract.ts', import.meta.url).href

const fixture = Effect.fnUntraced(function* (
  exportName = 'changelogConfig',
  projections = '{ empty: { include: () => false } }',
) {
  const fs = yield* FileSystem.FileSystem
  const root = yield* fs.makeTempDirectoryScoped({ prefix: 'changelog-cli-' })
  yield* fs.makeDirectory(`${root}/.changelog`)
  yield* fs.writeFileString(
    `${root}/.changelog/2026-11-20-chat.ts`,
    `export const entry = { title: 'Chat', summary: 'Talk.' }\n`,
  )
  const file = `${root}/changelog.config.mjs`
  yield* fs.writeFileString(
    file,
    `import { makeChangelogContract, NonEmptyTrimmedString } from ${yield* Schema.encodeEffect(Schema.fromJsonString(Schema.String))(contractModule)}
const value = {
  contract: makeChangelogContract({ product: 'cli-test', text: NonEmptyTrimmedString, fields: {} }),
  root: ${yield* Schema.encodeEffect(Schema.fromJsonString(Schema.String))(root)},
  sourcePaths: [],
  screenshots: { viewports: [], schemes: [], themes: {}, inputs: [], renderText: (text) => text },
  projections: ${projections}
}
${exportName === 'default' ? 'export default value' : `export const ${exportName} = value`}
`,
  )
  return { fs, root, file }
})

const executeCli = Effect.fnUntraced(function* (args: ReadonlyArray<string>) {
  const child = yield* ChildProcess.make(
    process.execPath,
    ['--experimental-strip-types', new URL('./cli-main.ts', import.meta.url).pathname, ...args],
    { stdin: 'ignore', stdout: 'pipe', stderr: 'pipe' },
  )
  const [stdout, stderr, code] = yield* Effect.all(
    [
      Stream.mkString(Stream.decodeText(child.stdout)),
      Stream.mkString(Stream.decodeText(child.stderr)),
      child.exitCode,
    ],
    { concurrency: 'unbounded' },
  )
  return { stdout, stderr, code }
})

describe('changelog CLI', () => {
  it.effect('builds a manifest with the requested machine version and projection', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { fs, root, file } = yield* fixture()
        const out = `${root}/output`
        yield* runChangelogCli([
          'build',
          '--config',
          file,
          '--version',
          'release-42',
          '--out',
          out,
          '--projection',
          'all',
        ])
        const manifest = contract.decodeManifest(
          yield* fs
            .readFileString(`${out}/${CHANGELOG_MANIFEST_FILENAME}`)
            .pipe(Effect.flatMap(Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown)))),
        )
        expect(manifest.build.machineVersion).toBe('release-42')
        expect(manifest.entries.map((entry) => entry.title)).toEqual(['Chat'])
        yield* runChangelogCli([
          'build',
          '--config',
          file,
          '--version',
          'release-42',
          '--out',
          out,
          '--projection',
          'empty',
        ])
        const projected = contract.decodeManifest(
          yield* fs
            .readFileString(`${out}/${CHANGELOG_MANIFEST_FILENAME}`)
            .pipe(Effect.flatMap(Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown)))),
        )
        expect(projected.entries).toEqual([])
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect(
    'requires a projection choice only when configured and reserves all for the full manifest',
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const { fs, root, file } = yield* fixture()
          const args = ['build', '--config', file, '--version', 'test', '--out', `${root}/out`]
          const omitted = yield* Effect.flip(runChangelogCli(args))
          expect(omitted._tag).toBe('ChangelogCompileError')
          expect(omitted.message).toContain('configured projections require an explicit projection')
          expect(omitted.message).toContain('--projection all')
          expect(yield* fs.exists(`${root}/out`)).toBe(false)

          const unconfigured = yield* fixture('changelogConfig', '{}')
          yield* runChangelogCli([
            'build',
            '--config',
            unconfigured.file,
            '--version',
            'test',
            '--out',
            `${unconfigured.root}/out`,
          ])
          const reserved = yield* fixture('changelogConfig', '{ all: { include: () => false } }')
          const error = yield* Effect.flip(
            runChangelogCli([
              'build',
              '--config',
              reserved.file,
              '--version',
              'test',
              '--out',
              `${reserved.root}/out`,
              '--projection',
              'all',
            ]),
          )
          expect(error._tag).toBe('ChangelogConfigError')
          expect(error.message).toContain('reserved')
        }),
      ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect('excludes entries whose include callback returns undefined', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { fs, root, file } = yield* fixture(
          'changelogConfig',
          '{ invalid: { include: () => undefined } }',
        )
        yield* runChangelogCli([
          'build',
          '--config',
          file,
          '--version',
          'test',
          '--out',
          `${root}/out`,
          '--projection',
          'invalid',
        ])
        const manifest = yield* Schema.decodeEffect(Schema.fromJsonString(contract.Manifest))(
          yield* fs.readFileString(`${root}/out/${CHANGELOG_MANIFEST_FILENAME}`),
        )
        expect(manifest.entries).toEqual([])
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect('prints expected executable failures without stack traces and exits nonzero', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { root, file } = yield* fixture()
        for (const { args, diagnostic } of [
          {
            args: ['build', '--config', file, '--version', 'test', '--out', `${root}/out`],
            diagnostic: 'configured projections require an explicit projection',
          },
          {
            args: [
              'build',
              '--config',
              `${root}/missing.mjs`,
              '--version',
              'test',
              '--out',
              `${root}/out`,
            ],
            diagnostic: 'cannot load config',
          },
          {
            args: ['build', '--config', file, '--out', `${root}/out`],
            diagnostic: 'Missing required flag: --version',
          },
        ]) {
          const result = yield* executeCli(args)
          expect(result.code).not.toBe(0)
          const output = result.stdout + result.stderr
          expect(output).not.toMatch(/\n\s+at /)
          expect(output).not.toContain('FiberFailure')
          expect(output).toContain(diagnostic)
        }
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect('writes JSON Schema without requiring rendered entries', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { fs, root, file } = yield* fixture()
        const out = `${root}/schemas/manifest.json`
        yield* runChangelogCli(['schema', '--config', file, '--out', out])
        const schema = yield* Schema.decodeEffect(
          Schema.fromJsonString(Schema.Struct({ type: Schema.String })),
        )(yield* fs.readFileString(out))
        expect(schema.type).toBe('object')
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect('accepts named config and default exports', () =>
    Effect.scoped(
      Effect.gen(function* () {
        for (const name of ['config', 'default']) {
          const { file, root } = yield* fixture(name)
          expect((yield* loadCliConfig(file)).root).toBe(root)
        }
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect(
    'rejects missing config exports, unknown projections and missing required options',
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const { fs, root, file } = yield* fixture()
          yield* fs.writeFileString(`${root}/invalid.mjs`, 'export const unrelated = {}\n')
          expect((yield* Effect.flip(loadCliConfig(`${root}/invalid.mjs`)))._tag).toBe(
            'ChangelogConfigError',
          )
          const projection = yield* Effect.flip(
            runChangelogCli([
              'build',
              '--config',
              file,
              '--version',
              'test',
              '--out',
              `${root}/out`,
              '--projection',
              'missing',
            ]),
          )
          expect(projection._tag).toBe('ChangelogConfigError')
          const missing = yield* Effect.flip(
            runChangelogCli(['build', '--config', file, '--out', `${root}/out`]),
          )
          expect(missing._tag).toBe('ShowHelp')
        }),
      ).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect('dispatches check to the Git-aware enforcement API', () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { file } = yield* fixture()
        const error = yield* Effect.flip(
          runChangelogCli(['check', '--config', file, '--base', 'missing-ref']),
        )
        expect(error._tag).toBe('ChangelogGitError')
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )
})
