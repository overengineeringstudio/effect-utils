import { createHash } from 'node:crypto'
import { homedir } from 'node:os'
import { join, resolve, sep } from 'node:path'

import { Effect } from 'effect'
import * as FileSystem from 'effect/FileSystem'

import { captureDeletionIdentity } from './store-pinned-deletion.ts'
import { inspectPoolHeadHistory } from './store-pool-head-history.ts'
import { runPoolCommand } from './store-pool-install.ts'
import { PoolError } from './store-pool-state.ts'

/** Pin the configured immutable policy without disabling mandatory Git hooks.
 * Git never performs source checkout; raw plumbing cannot run conversion programs. */
export const requirePlainPoolCheckout = ({ path }: { path: string }) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const git = (args: ReadonlyArray<string>) =>
      runPoolCommand({
        cwd: path,
        command: 'git',
        args: ['--no-replace-objects', ...args],
        env: { GIT_NO_LAZY_FETCH: '1' },
      })
    const configuration = (yield* git(['config', '--null', '--list'])).split('\0')
    for (const entry of configuration) {
      const separator = entry.indexOf('\n')
      if (separator === -1) continue
      const key = entry.slice(0, separator).toLowerCase()
      const value = entry.slice(separator + 1)
      if (
        (/^filter\..*\.(smudge|process)$/u.test(key) && value !== '') ||
        (key === 'core.fsmonitor' && value !== '' && value !== 'false')
      )
        return yield* new PoolError({
          message: 'Plain allocation refuses configured checkout filters or fsmonitor programs',
        })
    }
    const hooks = (yield* git([
      'config',
      '--includes',
      '--show-scope',
      '--show-origin',
      '--path',
      '-z',
      '--get-all',
      'core.hooksPath',
    ])).split('\0')
    const hooksPath = hooks[2] ?? ''
    const origin = `file:${process.env.GIT_CONFIG_GLOBAL ?? join(homedir(), '.gitconfig')}`
    if (hooks.length !== 4 || hooks[0] !== 'global' || hooks[1] !== origin || hooks[3] !== '')
      return yield* new PoolError({
        message:
          'Plain allocation requires only the managed global hooks policy; repository, system and command overrides are refused',
      })
    if (
      !/^\/nix\/store\/[0-9abcdfghijklmnpqrsvwxyz]{32}-[^/]+(?:\/.*)?$/u.test(hooksPath) ||
      resolve(hooksPath) !== hooksPath ||
      (yield* fs.realPath(hooksPath)) !== hooksPath ||
      (yield* fs.lstat(hooksPath)).type !== 'Directory'
    )
      return yield* new PoolError({
        message:
          'Plain allocation requires a canonical immutable /nix/store core.hooksPath directory',
      })
    return { hooksPath }
  })

export const inspectPlainPoolSource = ({
  path,
  bare,
  commit,
  branch,
}: {
  path: string
  bare: string
  commit: string
  branch: string
}) =>
  Effect.gen(function* () {
    yield* requirePlainPoolCheckout({ path })
    const fs = yield* FileSystem.FileSystem
    const git = (args: ReadonlyArray<string>) =>
      runPoolCommand({
        cwd: path,
        command: 'git',
        args: [
          '--no-optional-locks',
          '--no-replace-objects',
          '-c',
          'core.fsmonitor=false',
          '-c',
          'core.untrackedCache=false',
          ...args,
        ],
        env: { GIT_NO_LAZY_FETCH: '1' },
      })
    if (
      (yield* fs.realPath(path)) !== path ||
      (yield* git(['rev-parse', 'HEAD'])) !== commit ||
      (yield* git(['symbolic-ref', 'HEAD'])) !== `refs/heads/${branch}` ||
      (yield* git(['rev-parse', '--path-format=absolute', '--git-common-dir'])) !== bare ||
      (yield* fs.exists(join(path, '.branchy-teardown')))
    )
      return yield* new PoolError({
        message: 'Plain slot changed or contains project state; retained without cleanup',
      })
    const admin = yield* git(['rev-parse', '--absolute-git-dir'])
    if (
      (yield* fs.realPath(admin)) !== admin ||
      (yield* fs.readFileString(join(admin, 'gitdir'))).trim() !== join(path, '.git')
    )
      return yield* new PoolError({ message: 'Plain slot Git registration changed' })
    const gitLink = join(path, '.git')
    if (
      (yield* fs.lstat(gitLink)).type !== 'File' ||
      (yield* fs.readFileString(gitLink)).trim() !== `gitdir: ${admin}`
    )
      return yield* new PoolError({ message: 'Plain slot Git link changed' })
    const objectFormat = yield* git(['rev-parse', '--show-object-format'])
    if (objectFormat !== 'sha1' && objectFormat !== 'sha256')
      return yield* new PoolError({ message: 'Unsupported Git object format' })
    // Read actual bytes, not index stat-cache or clean/smudge filters. NUL-delimited
    // tree records retain whitespace in filenames. Submodules are not plain slots.
    const tree = yield* git(['ls-tree', '-rz', '--full-tree', 'HEAD'])
    const tracked = new Map<string, { mode: string; oid: string }>()
    const directories = new Set<string>()
    for (const record of tree.split('\0')) {
      if (record === '') continue
      const tab = record.indexOf('\t')
      const [mode, type, oid] = record.slice(0, tab).split(' ')
      const relative = record.slice(tab + 1)
      const file = resolve(path, relative)
      const components = relative.split('/')
      if (
        tab < 0 ||
        type !== 'blob' ||
        oid === undefined ||
        mode === undefined ||
        !['100644', '100755', '120000'].includes(mode) ||
        components.some(
          (part) => part === '' || part === '.' || part === '..' || part === '.git',
        ) ||
        !file.startsWith(`${path}${sep}`) ||
        tracked.has(relative)
      )
        return yield* new PoolError({ message: 'Non-plain Git tree entry' })
      tracked.set(relative, { mode, oid })
      for (let length = 1; length < components.length; length++)
        directories.add(components.slice(0, length).join('/'))
    }
    // Metadata only: never refresh the index, run status/diff, or invoke filters.
    const indexed = new Set<string>()
    for (const record of (yield* git(['ls-files', '--stage', '-z'])).split('\0')) {
      if (record === '') continue
      const tab = record.indexOf('\t')
      const [mode, oid, stage] = record.slice(0, tab).split(' ')
      const relative = record.slice(tab + 1)
      const expected = tracked.get(relative)
      if (
        tab < 0 ||
        stage !== '0' ||
        expected === undefined ||
        indexed.has(relative) ||
        mode !== expected.mode ||
        oid !== expected.oid
      )
        return yield* new PoolError({ message: 'Plain source index differs from HEAD' })
      indexed.add(relative)
    }
    if (indexed.size !== tracked.size)
      return yield* new PoolError({ message: 'Plain source index omits HEAD entries' })
    // Enumerate every directory ourselves, including ignored and empty ones.
    // lstat keeps symlinked directories out of traversal.
    const pending = ['']
    while (pending.length > 0) {
      const directory = pending.pop()
      if (directory === undefined) break
      for (const name of yield* fs.readDirectory(join(path, directory))) {
        const relative = directory === '' ? name : `${directory}/${name}`
        if (relative === '.git') continue
        const info = yield* fs.lstat(join(path, relative))
        if (directories.has(relative) && info.type === 'Directory') {
          pending.push(relative)
        } else if (!tracked.has(relative) || info.type === 'Directory') {
          return yield* new PoolError({
            message: 'Plain slot contains unexpected filesystem state; retained without cleanup',
          })
        }
      }
    }
    for (const [relative, { mode, oid }] of tracked) {
      const file = join(path, relative)
      const info = yield* fs.lstat(file)
      if (
        (mode === '120000' && info.type !== 'SymbolicLink') ||
        (mode !== '120000' && info.type !== 'File') ||
        (mode === '100755' && (info.mode & 0o111) === 0) ||
        (mode === '100644' && (info.mode & 0o111) !== 0)
      )
        return yield* new PoolError({ message: 'Plain source file type or mode changed' })
      const bytes =
        mode === '120000' ? Buffer.from(yield* fs.readLink(file)) : yield* fs.readFile(file)
      const actual = createHash(objectFormat)
        .update(`blob ${bytes.byteLength}\0`)
        .update(bytes)
        .digest('hex')
      if (actual !== oid)
        return yield* new PoolError({ message: 'Plain source bytes changed; no reset permitted' })
    }
    const chain = yield* captureDeletionIdentity({ rootPath: '/', path })
    const identity = chain.at(-1)
    if (identity?._tag !== 'Inode')
      return yield* new PoolError({ message: 'Plain slot needs stable inode identity' })
    const adminChain = yield* captureDeletionIdentity({ rootPath: '/', path: admin })
    const adminIdentity = adminChain.at(-1)
    if (adminIdentity?._tag !== 'Inode')
      return yield* new PoolError({ message: 'Plain slot needs stable Git admin identity' })
    const history = yield* inspectPoolHeadHistory({ path, admin, commit })
    const bytes = Number(
      (yield* runPoolCommand({ cwd: path, command: 'du', args: ['-s', '-B1', '--', path] })).split(
        /\s/u,
      )[0],
    )
    const adminBytes = Number(
      (yield* runPoolCommand({ cwd: path, command: 'du', args: ['-s', '-B1', '--', admin] })).split(
        /\s/u,
      )[0],
    )
    if (
      !Number.isSafeInteger(bytes) ||
      !Number.isSafeInteger(adminBytes) ||
      bytes < 0 ||
      adminBytes < 0
    )
      return yield* new PoolError({ message: 'Plain slot disk accounting unavailable' })
    return {
      admin,
      dev: identity.dev,
      ino: identity.ino,
      adminDev: adminIdentity.dev,
      adminIno: adminIdentity.ino,
      historyDigest: history.digest,
      historyBytes: history.byteLength,
      bytes: bytes + adminBytes,
      rootBytes: bytes,
      adminBytes,
    }
  })
