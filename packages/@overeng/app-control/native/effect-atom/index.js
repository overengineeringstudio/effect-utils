// Generated file - DO NOT EDIT
// Source: index.js.genie.ts
// Generated from packages/@overeng/app-control/src/effect-atom/index.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:81d2d99ab3eaa661bdf1bfa69107bc0fa134aaa9856ba2a99d6d56f1d7138dde
// packages/@overeng/app-control/src/effect-atom/index.ts
import { Cause, Context, Effect, Exit, Fiber, Option, Schema, Scope } from "effect";
import { Atom, AtomRegistry } from "effect/reactivity";
import * as React from "react";
import {
  defineApp
} from "../app.js";
import {
  asyncQuery,
  projectedQuery
} from "../async.js";
import { canonical } from "../registry.js";
import { effectSchemas } from "../schema.js";
import { enable } from "../enable.js";
import { TaskRef } from "../schema.js";

class AppTask extends Context.Service()("@overeng/app-control/effect-atom/AppTask") {
  static start(...args) {
    return Effect.flatMap(AppTask, (service) => args.length === 1 ? service.start(undefined, args[0]) : service.start(args[0], args[1]));
  }
  static refetch(query, input) {
    return Effect.flatMap(AppTask, (service) => service.refetch(query, input));
  }
  static refetchActive() {
    return Effect.flatMap(AppTask, (service) => service.refetchActive);
  }
}
var isEffectQuery = (query) => ("runLoad" in query) && typeof query.runLoad === "function";

class DuplicateEffectError extends Error {
  tag = "DuplicateEffect";
  constructor() {
    super("Schema belongs to a duplicate Effect installation. Make effect a peer dependency and deduplicate the workspace; alternatively bind AtomApp.withSchemas(theAdopterSchemaNamespace).");
    this.name = "DuplicateEffectError";
  }
}
var bindAtomApp = (api) => {
  const compile = effectSchemas(api);
  const astPrototype = Object.getPrototypeOf(Object.getPrototypeOf(api.String.ast));
  const check = ({
    value,
    seen = new WeakSet
  }) => {
    if (typeof value !== "object" || value === null || seen.has(value) === true)
      return;
    if ("~effect/Schema" in value && "_tag" in value && Object.prototype.isPrototypeOf.call(astPrototype, value) === false)
      throw new DuplicateEffectError;
    seen.add(value);
    for (const [key, child] of Object.entries(value))
      if (key !== "annotations" && key !== "context")
        check({ value: child, seen });
  };
  const schemas = (schema) => {
    check({ value: schema.ast });
    return compile(schema);
  };
  return {
    query: (schema, options) => (atom) => ({
      atom,
      schema: schemas(schema),
      ...options
    }),
    command: (schema, handler, options) => {
      const errors = typeof handler === "function" ? options?.errors : handler.errors;
      const metadata = {
        input: schemas(schema),
        ...options?.output !== undefined ? { output: options.output } : {},
        ...errors !== undefined ? { errors: schemas(errors) } : {}
      };
      if (typeof handler === "function")
        return {
          ...metadata,
          ...options?.description !== undefined && options.description !== "" ? { description: options.description } : {},
          run: ({ input, run }) => run(handler(input))
        };
      const { optimistic, apply, rollback } = handler;
      return {
        ...metadata,
        ...optimistic !== undefined ? { optimistic } : {},
        ...apply !== undefined ? { apply: ({ input, run }) => run(apply(input)) } : {},
        task: ({ input, ctx, run }) => run(handler.task(input, ctx)),
        ...rollback !== undefined ? {
          rollback: ({ input, before, error: taskError, run }) => run(rollback(input, before, taskError))
        } : {},
        ...handler.key !== undefined ? { key: handler.key } : {},
        ...handler.description !== undefined && handler.description !== "" ? { description: handler.description } : {}
      };
    },
    asyncQuery: (input, value, loadEffect, options) => ({
      ...asyncQuery(schemas(input), schemas(value), (queryInput) => Effect.runPromise(Effect.scoped(loadEffect(queryInput))), {
        ...options?.description !== undefined && options.description !== "" ? { description: options.description } : {},
        ...options?.refetch !== undefined && options.refetch !== "" ? { refetch: options.refetch } : {},
        ...options?.errors !== undefined ? { errors: schemas(options.errors) } : {}
      }),
      runLoad: ({ input: queryInput, run }) => run(loadEffect(queryInput))
    }),
    projectedQuery: (sources, select, options) => projectedQuery(sources, select, {
      ...options?.description !== undefined && options.description !== "" ? { description: options.description } : {},
      ...options?.value !== undefined ? { value: schemas(options.value) } : {},
      ...options?.errors !== undefined ? { errors: schemas(options.errors) } : {}
    }),
    make: (name, initial, build) => {
      const registry = AtomRegistry.make();
      const scope = Scope.makeUnsafe();
      const base = Atom.make(initial).pipe(Atom.keepAlive);
      const visible = Atom.make(initial).pipe(Atom.keepAlive);
      registry.get(base);
      registry.get(visible);
      const update = (f) => Effect.sync(() => registry.update(base, f));
      const commit = (f) => Effect.flatMap(Effect.serviceOption(AppTask), (service) => Effect.sync(() => {
        const write = () => registry.update(base, f);
        if (Option.isSome(service) === true)
          service.value.commit(write);
        else
          write();
      }));
      const definition = build({
        state: visible,
        update,
        commit,
        read: (atom) => registry.get(atom)
      });
      const errors = definition.errors !== undefined ? schemas(definition.errors) : undefined;
      const runScoped = async (effect) => {
        const fiber = await Effect.runPromise(Effect.forkIn(Effect.scoped(effect), scope));
        const exit = await Effect.runPromiseExit(Fiber.join(fiber));
        if (Exit.isFailure(exit) === true)
          throw Cause.squash(exit.cause);
        return exit.value;
      };
      const scoped = ({
        effect,
        service
      }) => runScoped(effect.pipe(Effect.provideService(AppTask, service)));
      const loaders = new Map;
      const bindLoader = (query) => {
        const existing = loaders.get(query);
        if (existing !== undefined)
          return existing;
        const runLoad = isEffectQuery(query) === true ? query.runLoad : undefined;
        const bound = runLoad !== undefined ? { ...query, load: (input) => runLoad({ input, run: runScoped }) } : query;
        loaders.set(query, bound);
        return bound;
      };
      const serviceFor = (context) => ({
        commit: (write) => ("commit" in context) ? context.commit(write) : write(),
        start: (taskName, work) => Effect.sync(() => taskName === undefined ? context.task(() => scoped({ effect: work, service: serviceFor(context) })) : context.task(taskName, () => scoped({ effect: work, service: serviceFor(context) }))),
        refetch: (query, input) => Effect.sync(() => context.refetch(bindLoader(query), input)),
        refetchActive: Effect.sync(() => context.refetchActive())
      });
      const queries = Object.fromEntries(Object.entries(definition.queries).map(([queryName, query]) => [
        queryName,
        "atom" in query ? {
          schema: query.schema,
          description: query.description,
          select: () => registry.get(query.atom)
        } : query.kind === "async" ? bindLoader(query) : {
          ...query,
          sources: Object.fromEntries(Object.entries(query.sources).map(([key, source]) => [key, bindLoader(source)]))
        }
      ]));
      const commands = Object.fromEntries(Object.entries(definition.commands).map(([commandName, command]) => {
        const runner = (context) => (effect) => scoped({ effect, service: serviceFor(context) });
        const metadata = {
          input: command.input,
          ...command.description !== undefined && command.description !== "" ? { description: command.description } : {},
          ...command.output !== undefined ? { output: command.output } : {},
          ...command.errors !== undefined ? { errors: command.errors } : {}
        };
        if ("run" in command)
          return [
            commandName,
            {
              ...metadata,
              run: (context, input) => command.run({ input, run: runner(context) })
            }
          ];
        const { optimistic, apply, rollback } = command;
        return [
          commandName,
          {
            ...metadata,
            ...optimistic !== undefined ? { optimistic } : {},
            ...apply !== undefined ? {
              apply: (context, input) => apply({ input, run: runner(context) })
            } : {},
            task: (ctx, input) => command.task({
              input,
              ctx: {
                ...ctx,
                refetch: (query, queryInput) => ctx.refetch(bindLoader(query), queryInput)
              },
              run: runner(ctx)
            }),
            ...rollback !== undefined ? {
              rollback: (context, input, before, error) => rollback({ input, before, error, run: runner(context) })
            } : {},
            ...command.key !== undefined ? { key: command.key } : {}
          }
        ];
      }));
      const app = defineApp({
        identity: { app: name },
        state: {
          get: () => registry.get(base),
          subscribeCommits: (listener) => registry.subscribe(base, listener),
          project: (state) => registry.set(visible, state)
        },
        queries,
        commands,
        ...errors !== undefined ? { errors } : {}
      });
      const control = app.control;
      let closed = false;
      const close = async () => {
        if (closed === true)
          return;
        closed = true;
        app.dispose();
        await Effect.runPromise(Scope.close(scope, Exit.void));
        registry.dispose();
      };
      return {
        ...app,
        control,
        close,
        dispose: () => {
          close();
        }
      };
    }
  };
};
var AtomApp = { ...bindAtomApp(Schema), withSchemas: bindAtomApp };
function useQuery(query, ...args) {
  const cached = React.useRef(undefined);
  const key = canonical(args);
  const snapshot = () => {
    const next = query.peek(...args);
    if (cached.current === undefined || cached.current.key !== key || cached.current.query !== query || cached.current.envelope.revision !== next.revision)
      cached.current = { key, query, envelope: next };
    return cached.current.envelope;
  };
  const subscription = React.useRef({ key, args });
  if (subscription.current.key !== key)
    subscription.current = { key, args };
  const stableArgs = subscription.current.args;
  const subscribe = React.useCallback((listener) => query.subscribe(listener, stableArgs[0]), [query, stableArgs]);
  return React.useSyncExternalStore(subscribe, snapshot, snapshot);
}
var useSnapshot = (app, selections) => {
  const key = canonical(selections);
  const cached = React.useRef(undefined);
  const snapshot = () => {
    const next = app.peekSnapshot(selections);
    if (cached.current === undefined || cached.current.app !== app || cached.current.key !== key || cached.current.frame.revision !== next.revision)
      cached.current = { app, key, frame: next };
    return cached.current.frame;
  };
  const subscription = React.useRef({ key, selections });
  if (subscription.current.key !== key)
    subscription.current = { key, selections };
  const stableSelections = subscription.current.selections;
  const subscribe = React.useCallback((listener) => app.watch(listener, stableSelections), [app, stableSelections]);
  return React.useSyncExternalStore(subscribe, snapshot, snapshot);
};
var useTask = (command, key) => {
  const selection = canonical(key);
  const cached = React.useRef(undefined);
  const snapshot = () => {
    const next = command.task(key);
    if (cached.current === undefined || cached.current.command !== command || cached.current.key !== selection || cached.current.envelope.revision !== next.revision)
      cached.current = { command, key: selection, envelope: next };
    return cached.current.envelope;
  };
  return React.useSyncExternalStore(command.subscribe, snapshot, snapshot).value;
};
export {
  AppTask,
  AtomApp,
  DuplicateEffectError,
  TaskRef,
  enable,
  useQuery,
  useSnapshot,
  useTask
};
