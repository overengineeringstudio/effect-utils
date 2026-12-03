import { spawnSync } from 'node:child_process'
import { join, resolve } from 'node:path'

import { NodeServices } from '@effect/platform-node'
import { describe, it } from '@effect/vitest'
import { Effect, Exit, Schema } from 'effect'
import * as FileSystem from 'effect/FileSystem'
import { expect } from 'vitest'

import { Vitest } from '@overeng/utils-dev/node-vitest'

import * as Git from '../core/git.ts'
import {
  protectPlainPoolRoot,
  requirePlainPoolCustody,
  transferPlainPoolCustody,
} from './store-pool-plain-custody.ts'
import { inspectPlainPoolSource, requirePlainPoolCheckout } from './store-pool-plain-source.ts'
import { PlainPoolRequest } from './store-pool-plain.ts'

const withTestCtx = Vitest.makeWithTestCtx({ makeLayer: () => NodeServices.layer })
const makeFixture = ({ trackedTeardown = false } = {}) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped())
    const bare = join(root, 'repo.git')
    const seed = join(root, 'seed')
    const path = join(root, 'slot')
    const branch = 'mr-pool/plain/fixture'
    yield* fs.makeDirectory(seed)
    yield* fs.writeFileString(join(seed, 'source.txt'), 'real source\n')
    yield* fs.makeDirectory(join(seed, 'nested'))
    yield* fs.writeFileString(join(seed, 'nested', 'tracked.txt'), 'nested source\n')
    yield* fs.writeFileString(join(seed, '.gitignore'), 'ignored/\n')
    if (trackedTeardown)
      yield* fs.writeFileString(
        join(seed, '.branchy-teardown'),
        `#!/bin/sh\nprintf ran > ${JSON.stringify(join(bare, 'tracked-hook-sentinel'))}\n`,
      )
    const inheritedGlobal = process.env.MEGAREPO_TEST_INHERITED_GIT_CONFIG_GLOBAL
    const previousGlobal = process.env.GIT_CONFIG_GLOBAL
    if (inheritedGlobal === undefined || previousGlobal === undefined)
      return yield* Effect.die(
        'Hermetic Git setup must capture the normal policy before fixture setup',
      )
    const policyEnv = { ...process.env }
    if (inheritedGlobal === '') delete policyEnv.GIT_CONFIG_GLOBAL
    else policyEnv.GIT_CONFIG_GLOBAL = inheritedGlobal
    const normal = spawnSync('git', ['config', '--global', '--path', '--get', 'core.hooksPath'], {
      cwd: root,
      env: policyEnv,
      encoding: 'utf8',
    })
    if (normal.error !== undefined || (normal.status !== 0 && normal.status !== 1))
      return yield* Effect.die('Cannot read the normal global Git hook policy')
    const hooksPath = yield* fs.realPath(
      normal.status === 0
        ? normal.stdout.trim()
        : resolve(
            yield* Git.runCommand({ cwd: root, args: ['--exec-path'] }),
            '../../share/git-core/templates/hooks',
          ),
    )
    const fixtureGlobal = join(root, 'fixture-global-gitconfig')
    yield* fs.writeFileString(
      fixtureGlobal,
      `${yield* fs.readFileString(previousGlobal)}\n[core]\n\thooksPath = ${JSON.stringify(hooksPath)}\n`,
    )
    yield* Effect.acquireRelease(
      Effect.sync(() => {
        process.env.GIT_CONFIG_GLOBAL = fixtureGlobal
      }),
      () =>
        Effect.sync(() => {
          process.env.GIT_CONFIG_GLOBAL = previousGlobal
        }),
    )
    yield* Git.runCommand({ cwd: root, args: ['init', '--bare', bare] })
    const git = (args: ReadonlyArray<string>) => Git.runCommand({ cwd: bare, args })
    yield* git(['config', 'core.logAllRefUpdates', 'true'])
    yield* git([`--work-tree=${seed}`, 'add', '--all'])
    const tree = yield* git(['write-tree'])
    const commit = yield* git([
      '-c',
      'user.name=Pool Fixture',
      '-c',
      'user.email=fixture@example.com',
      'commit-tree',
      tree,
      '-m',
      'plain source',
    ])
    yield* git(['worktree', 'add', '-b', branch, path, commit])
    const target = { path, bare, branch, commit }
    return { fs, target, git, inspect: inspectPlainPoolSource(target) }
  })
const fixture = makeFixture()
const refused = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.gen(function* () {
    expect(Exit.isFailure(yield* Effect.exit(effect))).toBe(true)
  })

describe('plain pool source without census or deletion', () => {
  it.effect('qualifies real fixed-commit source and records raw history and disk', (test) =>
    Effect.gen(function* () {
      const { inspect } = yield* fixture
      const result = yield* inspect
      expect(result.dev).toMatch(/^\d+$/u)
      expect(result.adminIno).toMatch(/^\d+$/u)
      expect(result.historyDigest).toMatch(/^[a-f0-9]{64}$/u)
      expect(result.historyBytes).toBeGreaterThan(0)
      expect(result.bytes).toBe(result.rootBytes + result.adminBytes)
      expect(yield* inspect).toEqual(result)
    }).pipe(withTestCtx(test)),
  )
  it.effect('qualifies committed teardown source without invoking it', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect } = yield* makeFixture({ trackedTeardown: true })
      yield* inspect
      expect(yield* fs.exists(join(target.path, '.branchy-teardown'))).toBe(true)
      expect(yield* fs.exists(join(target.bare, 'tracked-hook-sentinel'))).toBe(false)
    }).pipe(withTestCtx(test)),
  )
  it.effect(
    'returns the effective immutable mandatory hook directory without overriding it',
    (test) =>
      Effect.gen(function* () {
        const { fs, target, git } = yield* fixture
        const { hooksPath } = yield* requirePlainPoolCheckout({ path: target.path })
        expect(hooksPath).toBe(yield* git(['config', '--path', '--get', 'core.hooksPath']))
        expect(hooksPath).toBe(yield* fs.realPath(hooksPath))
        expect(hooksPath).toMatch(/^\/nix\/store\//u)
      }).pipe(withTestCtx(test)),
  )
  it.effect('refuses tracked edits without resetting them', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect } = yield* fixture
      yield* fs.writeFileString(join(target.path, 'source.txt'), 'unpublished bytes\n')
      yield* refused(inspect)
      expect(yield* fs.readFileString(join(target.path, 'source.txt'))).toBe('unpublished bytes\n')
    }).pipe(withTestCtx(test)),
  )
  it.effect('refuses ignored project state', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect } = yield* fixture
      yield* fs.makeDirectory(join(target.path, 'ignored'))
      yield* fs.writeFileString(join(target.path, 'ignored', 'cache'), 'retain')
      yield* refused(inspect)
      expect(yield* fs.readFileString(join(target.path, 'ignored', 'cache'))).toBe('retain')
    }).pipe(withTestCtx(test)),
  )
  it.effect('refuses unexpected empty directories, including ignored and nested ones', (test) =>
    Effect.gen(function* () {
      for (const relative of ['unexpected', 'ignored', 'nested/unexpected']) {
        const { fs, target, inspect } = yield* fixture
        const directory = join(target.path, relative)
        yield* fs.makeDirectory(directory)
        yield* refused(inspect)
        expect((yield* fs.lstat(directory)).type).toBe('Directory')
        expect(yield* fs.readDirectory(directory)).toEqual([])
      }
    }).pipe(withTestCtx(test)),
  )
  it.effect('refuses untracked hooks without invoking them', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect } = yield* fixture
      yield* fs.writeFileString(join(target.path, '.branchy-teardown'), 'worktree:teardown\n')
      yield* refused(inspect)
      expect(yield* fs.exists(join(target.path, '.branchy-teardown'))).toBe(true)
    }).pipe(withTestCtx(test)),
  )
  it.effect(
    'refuses mutable global hook paths even when they contain a checkout hook, without executing it',
    (test) =>
      Effect.gen(function* () {
        const { fs, target, git } = yield* fixture
        const hooks = join(target.bare, 'fixture-hooks')
        const sentinel = join(target.bare, 'checkout-sentinel')
        yield* fs.makeDirectory(hooks)
        yield* fs.writeFileString(
          join(hooks, 'post-checkout'),
          `#!/bin/sh\nprintf ran > ${JSON.stringify(sentinel)}\n`,
        )
        yield* fs.chmod(join(hooks, 'post-checkout'), 0o700)
        yield* git(['config', '--global', 'core.hooksPath', hooks])
        const error = yield* requirePlainPoolCheckout({ path: target.bare }).pipe(Effect.flip)
        expect(error.message).toContain('canonical immutable')
        expect(yield* fs.exists(sentinel)).toBe(false)
      }).pipe(withTestCtx(test)),
  )
  it.effect(
    'refuses an empty mutable global hook directory rather than disabling mandatory hooks',
    (test) =>
      Effect.gen(function* () {
        const { fs, target, git } = yield* fixture
        const hooks = join(target.bare, 'empty-hooks')
        yield* fs.makeDirectory(hooks)
        yield* git(['config', '--global', 'core.hooksPath', hooks])
        const error = yield* requirePlainPoolCheckout({ path: target.bare }).pipe(Effect.flip)
        expect(error.message).toContain('canonical immutable')
      }).pipe(withTestCtx(test)),
  )
  it.effect('refuses configured checkout filters without executing them', (test) =>
    Effect.gen(function* () {
      const { fs, target, git } = yield* fixture
      const sentinel = join(target.bare, 'filter-sentinel')
      yield* git([
        'config',
        'filter.fixture.smudge',
        `sh -c 'printf ran > ${JSON.stringify(sentinel)}'`,
      ])
      yield* refused(requirePlainPoolCheckout({ path: target.bare }))
      expect(yield* fs.exists(sentinel)).toBe(false)
    }).pipe(withTestCtx(test)),
  )
  it.effect('raw bytes defeat assume-unchanged stat/index masking', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect } = yield* fixture
      yield* Git.runCommand({
        cwd: target.path,
        args: ['update-index', '--assume-unchanged', 'source.txt'],
      })
      yield* fs.writeFileString(join(target.path, 'source.txt'), 'hidden altered bytes\n')
      yield* refused(inspect)
    }).pipe(withTestCtx(test)),
  )
  it.effect('refuses index-only blob changes while preserving raw source bytes', (test) =>
    Effect.gen(function* () {
      const { fs, target, inspect, git } = yield* fixture
      const otherBlob = yield* git(['rev-parse', `${target.commit}:.gitignore`])
      yield* Git.runCommand({
        cwd: target.path,
        args: ['update-index', '--cacheinfo', `100644,${otherBlob},source.txt`],
      })
      yield* refused(inspect)
      expect(yield* fs.readFileString(join(target.path, 'source.txt'))).toBe('real source\n')
    }).pipe(withTestCtx(test)),
  )
  it.effect('refuses index-only mode changes and missing entries', (test) =>
    Effect.gen(function* () {
      for (const args of [
        ['--chmod=+x', 'source.txt'],
        ['--force-remove', 'source.txt'],
      ]) {
        const { fs, target, inspect } = yield* fixture
        yield* Git.runCommand({ cwd: target.path, args: ['update-index', ...args] })
        yield* refused(inspect)
        expect(yield* fs.readFileString(join(target.path, 'source.txt'))).toBe('real source\n')
      }
    }).pipe(withTestCtx(test)),
  )
  it.effect('records an authored HEAD excursion even after the original commit returns', (test) =>
    Effect.gen(function* () {
      const { target, git, inspect } = yield* fixture
      const before = yield* inspect
      const tree = yield* git(['write-tree'])
      const other = yield* git([
        '-c',
        'user.name=Pool Fixture',
        '-c',
        'user.email=fixture@example.com',
        'commit-tree',
        tree,
        '-m',
        'authored excursion',
      ])
      yield* Git.runCommand({ cwd: target.path, args: ['update-ref', 'HEAD', other] })
      yield* Git.runCommand({ cwd: target.path, args: ['update-ref', 'HEAD', target.commit] })
      expect((yield* inspect).historyDigest).not.toBe(before.historyDigest)
    }).pipe(withTestCtx(test)),
  )
  it.effect('rejects another expected branch without changing the root', (test) =>
    Effect.gen(function* () {
      const { target } = yield* fixture
      yield* refused(inspectPlainPoolSource({ ...target, branch: 'another' }))
    }).pipe(withTestCtx(test)),
  )
  it.effect(
    'keeps a persistent owned Git lock while ready and restores it after a refused transfer',
    (test) =>
      Effect.gen(function* () {
        const { target, inspect } = yield* fixture
        const checked = yield* inspect
        const custody = { ...target, ...checked, id: 'fixture' }
        yield* refused(requirePlainPoolCustody(custody))
        yield* protectPlainPoolRoot(custody)
        yield* requirePlainPoolCustody(custody)
        yield* refused(transferPlainPoolCustody(custody, Effect.fail('refused transfer')))
        yield* requirePlainPoolCustody(custody)
        expect(yield* inspect).toMatchObject({
          dev: checked.dev,
          ino: checked.ino,
          historyDigest: checked.historyDigest,
        })
      }).pipe(withTestCtx(test)),
  )
  it.effect('does not replace a foreign Git lock', (test) =>
    Effect.gen(function* () {
      const { target, inspect, git, fs } = yield* fixture
      const checked = yield* inspect
      yield* git(['worktree', 'lock', '--reason', 'foreign owner', target.path])
      yield* refused(protectPlainPoolRoot({ ...target, ...checked, id: 'fixture' }))
      expect((yield* fs.readFileString(join(checked.admin, 'locked'))).trim()).toBe('foreign owner')
    }).pipe(withTestCtx(test)),
  )
  it.effect('proves the selected object bytes rather than repository replacement refs', (test) =>
    Effect.gen(function* () {
      const { target, inspect, git, fs } = yield* fixture
      const before = yield* inspect
      const empty = join(target.bare, 'fixture-empty-tree')
      yield* fs.writeFileString(empty, '')
      const tree = yield* git(['hash-object', '-t', 'tree', '--no-filters', '-w', empty])
      const replacement = yield* git([
        '-c',
        'user.name=Pool Fixture',
        '-c',
        'user.email=fixture@example.com',
        'commit-tree',
        tree,
        '-m',
        'replacement',
      ])
      yield* git(['replace', target.commit, replacement])
      expect(yield* inspect).toEqual(before)
    }).pipe(withTestCtx(test)),
  )
  for (const scope of ['local', 'worktree'] as const)
    it.effect(`refuses ${scope} immutable policy before registration or materialization`, (test) =>
      Effect.gen(function* () {
        const { fs, target, git } = yield* fixture
        const { hooksPath } = yield* requirePlainPoolCheckout({ path: target.bare })
        const sentinel = join(target.bare, 'repository-hook-ran')
        const hook = join(target.bare, 'hooks', 'reference-transaction')
        yield* fs.writeFileString(hook, `#!/bin/sh\ntouch "${sentinel}"\n`)
        yield* fs.chmod(hook, 0o755)
        if (scope === 'worktree') yield* git(['config', 'extensions.worktreeConfig', 'true'])
        yield* git(['config', `--${scope}`, 'core.hooksPath', hooksPath])
        yield* refused(requirePlainPoolCheckout({ path: target.bare }))
        const blocked = join(target.bare, '..', 'blocked-slot')
        yield* refused(
          Git.createWorktree({
            repoPath: target.bare,
            worktreePath: blocked,
            branch: 'mr-pool/plain/blocked',
            createBranch: true,
            startPoint: target.commit,
            noCheckout: true,
            expectedHooksPath: hooksPath,
          }),
        )
        expect(yield* fs.exists(blocked)).toBe(false)
        expect(yield* fs.exists(sentinel)).toBe(false)
        expect(
          yield* git(['for-each-ref', '--format=%(refname)', 'refs/heads/mr-pool/plain/blocked']),
        ).toBe('')
      }).pipe(withTestCtx(test)),
    )
  it.effect('has no remove, wipe, clock or forced-census request surface', () =>
    Effect.gen(function* () {
      const decode = Schema.decodeUnknownEffect(PlainPoolRequest, { onExcessProperty: 'error' })
      for (const operation of ['remove', 'wipe', 'reset', 'force-census'])
        yield* refused(decode({ operation }))
      yield* refused(decode({ operation: 'refresh', now: 999999999999 }))
    }),
  )
})
