import { Schema } from 'effect'
import { Rpc, RpcGroup } from 'effect/rpc'
import { fromRpcGroup } from '../src/ir.ts'

export const State = Schema.Union([
  Schema.Struct({ _tag: Schema.Literal('queued'), jobId: Schema.String }),
  Schema.Struct({ _tag: Schema.Literal('running'), jobId: Schema.String }),
  Schema.Struct({ _tag: Schema.Literal('blocked'), blockedBy: Schema.String, reason: Schema.String }),
  Schema.Struct({ _tag: Schema.Literal('failed'), errorClass: Schema.String, retryable: Schema.Boolean, failedAt: Schema.String }),
  Schema.Struct({ _tag: Schema.Literal('done'), revision: Schema.Int }),
])
export const Failure = Schema.Union([
  Schema.Struct({ _tag: Schema.Literal('Unavailable'), correlationId: Schema.NonEmptyString, retryable: Schema.Literal(true), retryAfter: Schema.optionalKey(Schema.Number.check(Schema.isFinite(), Schema.isGreaterThanOrEqualTo(0))) }),
  Schema.Struct({ _tag: Schema.Literal('Forbidden'), correlationId: Schema.NonEmptyString, retryable: Schema.Literal(false), reason: Schema.Literals(['device', 'operation', 'edge']) }),
])
export const group = RpcGroup.make(Rpc.make('Example.Run', {
  payload: Schema.Struct({ commandId: Schema.NonEmptyString, sequence: Schema.Int.check(Schema.isGreaterThan(0)), payload: Schema.JsonObject }),
  success: Schema.Struct({ state: State }), error: Failure,
}))
export const contract = fromRpcGroup(group, { name: 'Example', version: 2, states: { Job: State } })
