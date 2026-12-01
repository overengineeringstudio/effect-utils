// Generated file - DO NOT EDIT
// Source: index.js.genie.ts
// Generated from packages/@overeng/app-control/src/react/index.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:a4785cf0f13ab02ecf9c34d0d0ac2ea788174f3b1915bf29db5db14e184dba7a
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
  ...options.error !== undefined ? { error: schemas(options.error) } : {},
  ...options.description !== undefined ? { description: options.description } : {}
});
var projectedQuery = (sources, select, options = {}) => ({
  ...coreProjectedQuery(sources, select, {
    ...options.value !== undefined ? { value: schemas(options.value) } : {},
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
      commit,
      refetch: ctx.refetch,
      refetchActive: ctx.refetchActive
    });
    const slots = {
      apply,
      task: (ctx, input, before) => task.run(input, context({ ctx, before })),
      ...task.rollback !== undefined ? {
        rollback: async (ctx, input, before, error) => {
          const action = await task.rollback(input, before, error, context({ ctx, before }));
          if (action !== undefined)
            commit(action);
        }
      } : {},
      ...task.key !== undefined ? { key: (input) => task.key(input) } : {},
      ...task.error !== undefined ? { errors: schemas(task.error) } : {}
    };
    return [name, { input: schemas(S.Struct(fields)), ...slots }];
  }));
  const core = defineApp({
    identity: { app: definition.name },
    state: port,
    queries,
    commands,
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
