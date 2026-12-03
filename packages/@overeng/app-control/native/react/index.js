// Generated file - DO NOT EDIT
// Source: index.js.genie.ts
// Generated from packages/@overeng/app-control/src/react/index.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:7910f53cf7de017b9481cc4cfb7bd654ec7fc5fbf9b729cadffe49ad6219cc5b
// packages/@overeng/app-control/src/react/index.ts
import { Schema as S } from "effect";
import {
  defineApp,
  externalStore
} from "../app.js";
import {
  asyncQuery as coreAsyncQuery,
  projectedQuery as coreProjectedQuery
} from "../async.js";
import { effectSchemas } from "../schema.js";
import { enable } from "../enable.js";
import { useQuery, useSnapshot, useTask } from "../effect-atom/index.js";
var schemas = effectSchemas(S);
var asyncQuery = (input, value, load, options = {}) => coreAsyncQuery(schemas(input), schemas(value), load, {
  ...options.refetch !== undefined ? { refetch: options.refetch } : {},
  ...options.errors !== undefined ? { errors: schemas(options.errors) } : {},
  ...options.description !== undefined ? { description: options.description } : {}
});
var projectedQuery = (sources, select, options = {}) => ({
  ...coreProjectedQuery(sources, select, {
    ...options.value !== undefined ? { value: schemas(options.value) } : {},
    ...options.errors !== undefined ? { errors: schemas(options.errors) } : {},
    ...options.description !== undefined ? { description: options.description } : {}
  }),
  sources
});
var reducerApp = (definition) => {
  let state = definition.initial;
  let disposed = false;
  const commitListeners = new Set;
  const commit = (action) => {
    if (disposed === true)
      return;
    state = definition.reduce(state, action);
    for (const listener of commitListeners)
      listener();
  };
  const port = externalStore({
    getState: () => state,
    subscribe: (listener) => {
      commitListeners.add(listener);
      return () => {
        commitListeners.delete(listener);
      };
    }
  });
  const queries = Object.fromEntries(Object.entries(definition.queries).map(([name, query]) => [
    name,
    "kind" in query ? query : { schema: schemas(query[0]), select: query[1] }
  ]));
  const commands = Object.fromEntries(Object.entries(definition.commands).map(([name, fields]) => {
    const task = definition.tasks?.[name];
    const apply = (_context, input) => {
      commit({ ...Object(input), type: name });
    };
    if (task === undefined)
      return [name, { input: schemas(S.Struct(fields)), run: apply }];
    const context = ({
      ctx,
      before
    }) => ({
      previous: before,
      get: () => state,
      commit: (action) => ctx.commit(() => commit(action)),
      update: commit,
      refetch: ctx.refetch,
      refetchActive: ctx.refetchActive,
      idempotencyKey: ctx.idempotencyKey
    });
    const slots = {
      ...task.optimistic !== undefined ? { optimistic: (input) => task.optimistic(input) } : { apply },
      task: (ctx, input, before) => task.run(input, context({ ctx, before })),
      ...task.rollback !== undefined ? {
        rollback: async (ctx, input, before, error) => {
          const action = await task.rollback(input, before, error, context({ ctx, before }));
          if (action !== undefined)
            commit(action);
        }
      } : {},
      ...task.key !== undefined ? { key: (input) => task.key(input) } : {},
      ...task.errors !== undefined ? { errors: schemas(task.errors) } : {}
    };
    return [name, { input: schemas(S.Struct(fields)), ...slots }];
  }));
  const core = defineApp({
    identity: { app: definition.name },
    state: port,
    queries,
    commands,
    ...definition.errors !== undefined ? { errors: schemas(definition.errors) } : {},
    ...definition.warn !== undefined ? { warn: definition.warn } : {}
  });
  return {
    queries: core.queries,
    commands: core.commands,
    control: core.control,
    snapshot: core.snapshot,
    peekSnapshot: core.peekSnapshot,
    subscribe: core.subscribe,
    watch: core.watch,
    idle: core.idle,
    refetchActive: core.refetchActive,
    dispose: () => {
      disposed = true;
      core.dispose();
      commitListeners.clear();
    }
  };
};
export {
  S,
  asyncQuery,
  enable,
  projectedQuery,
  reducerApp,
  useQuery,
  useSnapshot,
  useTask
};
