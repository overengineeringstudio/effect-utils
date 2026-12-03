import { join } from 'node:path'

import { Effect } from 'effect'
import * as FileSystem from 'effect/FileSystem'

import * as Git from '../core/git.ts'
import { captureDeletionIdentity } from './store-pinned-deletion.ts'
import { PoolError } from './store-pool-state.ts'

export interface PlainPoolCustody {
  readonly id: string
  readonly path: string
  readonly bare: string
  readonly branch: string
  readonly admin: string
  readonly dev: string
  readonly ino: string
  readonly adminDev: string
  readonly adminIno: string
}
const reason = (root: PlainPoolCustody) => `mr-pool-plain:${root.id}`

/** Caller retains ROOT. Dirty user bytes are preserved; custody never cleans them. */
export const protectPlainPoolRoot = (root: PlainPoolCustody) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const physical = (yield* captureDeletionIdentity({ rootPath: '/', path: root.path })).at(-1)
    const admin = (yield* captureDeletionIdentity({ rootPath: '/', path: root.admin })).at(-1)
    if (
      physical?._tag !== 'Inode' ||
      admin?._tag !== 'Inode' ||
      physical.dev !== root.dev ||
      physical.ino !== root.ino ||
      admin.dev !== root.adminDev ||
      admin.ino !== root.adminIno ||
      (yield* Git.getAbsoluteGitDir(root.path)) !== root.admin ||
      (yield* fs.readFileString(join(root.admin, 'gitdir'))).trim() !== join(root.path, '.git') ||
      (yield* Git.runCommand({ cwd: root.path, args: ['symbolic-ref', 'HEAD'] })) !==
        `refs/heads/${root.branch}`
    )
      return yield* new PoolError({
        message: 'Cannot protect a replaced plain root or Git registration',
      })
    const lock = join(root.admin, 'locked')
    if (yield* fs.exists(lock)) {
      if ((yield* fs.readFileString(lock)).trim() !== reason(root))
        return yield* new PoolError({ message: 'Plain root has a foreign Git lock' })
      return
    }
    yield* Git.runCommand({
      cwd: root.bare,
      args: ['worktree', 'lock', '--reason', reason(root), root.path],
    })
  })

export const requirePlainPoolCustody = (root: PlainPoolCustody) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    if ((yield* fs.readFileString(join(root.admin, 'locked'))).trim() !== reason(root))
      return yield* new PoolError({ message: 'Plain pool persistent custody barrier changed' })
  })

/** Transfer an exact owned Git barrier to the shared quarantine primitive. A
 * refused claim leaves the original tree protected; successful rename leaves
 * the shared primitive's owned lock/journal intact. No removal or forced unlock.
 */
export const transferPlainPoolCustody = <A, E, R>(
  root: PlainPoolCustody,
  action: Effect.Effect<A, E, R>,
) =>
  Effect.gen(function* () {
    yield* requirePlainPoolCustody(root)
    yield* Git.runCommand({ cwd: root.bare, args: ['worktree', 'unlock', root.path] })
    return yield* action.pipe(
      Effect.ensuring(
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem
          if (yield* fs.exists(root.path)) yield* protectPlainPoolRoot(root)
        }).pipe(Effect.catch((cause) => Effect.logError(cause))),
      ),
    )
  })
