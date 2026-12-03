import * as Http from 'node:http'
import { dirname } from 'node:path'

import { NodeHttpServer } from '@effect/platform-node'
import { Console, Effect, Layer, Option, Schedule, Schema, Stream } from 'effect'
import * as Cli from 'effect/cli'
import * as FileSystem from 'effect/FileSystem'
import { HttpRouter, HttpServerRequest, HttpServerResponse } from 'effect/http'

import { runPoolCommand } from '../../../store/store-pool-install.ts'
import {
  makePlainPoolController,
  PlainPoolConfig,
  PlainPoolRequest,
} from '../../../store/store-pool-plain.ts'
import { PoolError } from '../../../store/store-pool-state.ts'
import { privateSocket } from './pool-service.ts'

const socketFlag = Cli.Flag.String('socket')
const json = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown))
const decodeRequest = Schema.decodeEffect(Schema.fromJsonString(PlainPoolRequest), {
  onExcessProperty: 'error',
})
const send = ({ socket, request }: { socket: string; request: PlainPoolRequest }) =>
  Effect.gen(function* () {
    yield* privateSocket(socket)
    yield* Console.log(
      yield* runPoolCommand({
        cwd: dirname(socket),
        command: 'curl',
        args: [
          '--silent',
          '--show-error',
          '--fail-with-body',
          '--unix-socket',
          socket,
          '--header',
          'content-type: application/json',
          '--data-binary',
          json(request),
          'http://localhost/v1/plain-pool',
        ],
      }),
    )
  })

const service = Cli.Command.make(
  'service',
  { config: Cli.Flag.String('config'), socket: socketFlag },
  ({ config: configPath, socket }) =>
    Effect.gen(function* () {
      if (process.platform !== 'linux')
        return yield* new PoolError({ message: 'Plain pool quarantine requires Linux' })
      yield* privateSocket(socket)
      const fs = yield* FileSystem.FileSystem
      const info = yield* fs.lstat(configPath)
      if (
        info.type !== 'File' ||
        process.getuid === undefined ||
        Option.getOrUndefined(info.uid) !== process.getuid() ||
        (info.mode & 0o077) !== 0
      )
        return yield* new PoolError({
          message: 'Plain pool config must be owner-only regular file',
        })
      const config = yield* Schema.decodeEffect(Schema.fromJsonString(PlainPoolConfig), {
        onExcessProperty: 'error',
      })(yield* fs.readFileString(configPath))
      const pid = yield* runPoolCommand({
        cwd: config.base,
        command: 'systemctl',
        args: ['--user', 'show', config.serviceUnit, '--property=MainPID', '--value'],
      })
      if (pid !== String(process.pid))
        return yield* new PoolError({
          message: 'Plain pool must be configured user-service MainPID',
        })
      const controller = yield* makePlainPoolController(config)
      yield* Stream.fromSchedule(Schedule.spaced('30 seconds')).pipe(
        Stream.runForEach(() =>
          controller
            .execute({ operation: 'refresh' })
            .pipe(Effect.catch((cause) => Effect.logError(cause))),
        ),
        Effect.forkScoped,
      )
      const router = HttpRouter.addAll([
        HttpRouter.route(
          'POST',
          '/v1/plain-pool',
          Effect.gen(function* () {
            const incoming = yield* HttpServerRequest.HttpServerRequest
            const request = yield* decodeRequest(yield* incoming.text)
            return HttpServerResponse.jsonUnsafe({
              version: 1,
              result: yield* controller.execute(request),
            })
          }).pipe(
            Effect.catch((cause) =>
              Effect.gen(function* () {
                yield* Effect.logError(cause)
                return HttpServerResponse.jsonUnsafe(
                  {
                    version: 1,
                    error: 'Request failed; root/capacity retained, deletion disabled',
                  },
                  { status: 409 },
                )
              }),
            ),
          ),
        ),
        HttpRouter.route(
          'GET',
          '/healthz',
          Effect.succeed(
            HttpServerResponse.jsonUnsafe({
              version: 1,
              mode: 'plain',
              pid: process.pid,
              deletionDisabled: true,
            }),
          ),
        ),
      ])
      return yield* Layer.launch(
        HttpRouter.serve(router, { disableLogger: true, disableListenLog: true }).pipe(
          Layer.provide(NodeHttpServer.layer(() => Http.createServer(), { path: socket })),
        ),
      )
    }),
)

export const poolPlainCommand = Cli.Command.make('plain', {}).pipe(
  Cli.Command.withSubcommands([
    service,
    Cli.Command.make('allocate', { socket: socketFlag }, ({ socket }) =>
      send({ socket, request: { operation: 'allocate' } }),
    ),
    Cli.Command.make('claim', { socket: socketFlag, id: Cli.Flag.String('id') }, ({ socket, id }) =>
      send({ socket, request: { operation: 'claim', id } }),
    ),
    Cli.Command.make(
      'release',
      { socket: socketFlag, id: Cli.Flag.String('id'), token: Cli.Flag.String('token') },
      ({ socket, id, token }) => send({ socket, request: { operation: 'release', id, token } }),
    ),
    Cli.Command.make('refresh', { socket: socketFlag }, ({ socket }) =>
      send({ socket, request: { operation: 'refresh' } }),
    ),
    Cli.Command.make('status', { socket: socketFlag }, ({ socket }) =>
      send({ socket, request: { operation: 'status' } }),
    ),
  ]),
  Cli.Command.withDescription(
    'Source-only worktree pool; shared 24h quarantine, advisory activity checks, no deletion',
  ),
)
