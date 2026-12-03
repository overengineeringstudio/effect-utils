/* eslint-disable oxc/no-barrel-file -- This package entry point exposes the documented core contract across submodules. */
export * from './app.ts'
export * from './schema.ts'
export { AsyncValue, asyncError, asyncErrorSchema, asyncQuery, projectedQuery } from './async.ts'
export type {
  AsyncError,
  AsyncQuery,
  AsyncQueryOptions,
  ProjectedQuery,
  SourceInput,
  SourceValue,
  SourceValues,
} from './async.ts'
export { Control } from './registry.ts'
export type { Identity, Disposable, OpSpec, Transport } from './registry.ts'
export { ControlError } from './protocol.ts'
