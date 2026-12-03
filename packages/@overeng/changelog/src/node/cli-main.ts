#!/usr/bin/env node

import { NodeRuntime } from '@effect/platform-node'
import { Console, Effect } from 'effect'

import { runChangelogCli } from './cli.ts'

NodeRuntime.runMain(
  runChangelogCli(process.argv.slice(2)).pipe(
    /** Catch typed failures only; defects retain the runtime's full diagnostic reporting. */
    Effect.catch((error) => {
      if (error._tag === 'ShowHelp') {
        return Effect.sync(() => {
          process.exitCode = error.errors.length > 0 ? 1 : 0
        })
      }
      const message =
        'file' in error && error.file !== undefined
          ? `${error.file}: ${error.message}`
          : error.message
      return Console.error(`changelog: ${message}`).pipe(
        Effect.andThen(
          Effect.sync(() => {
            process.exitCode = 1
          }),
        ),
      )
    }),
  ),
)
