// Generated file - DO NOT EDIT
// Source: app.js.genie.ts
// Generated from packages/@overeng/app-control/src/app.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:6dd6e11334df9982ead101302b8a3fc72b72bc906dc06c013fc4b27337bc8a7a
// packages/@overeng/app-control/src/app.ts
import { Schema } from "effect";
import {
  asyncError,
  AsyncValue,
  combineErrors
} from "./async.js";
import { ControlError, decode } from "./protocol.js";
import { Control, canonical } from "./registry.js";
import {
  Empty,
  Null,
  TaskRef,
  description,
  documentSchema,
  parse,
  parseSync
} from "./schema.js";
var revisionSchema = { type: "integer", minimum: 0 };
var envelope = (value) => ({
  type: "object",
  additionalProperties: false,
  properties: { value, revision: revisionSchema },
  required: ["value", "revision"]
});
var receipt = (output) => documentSchema({
  type: "object",
  additionalProperties: false,
  required: ["result", "revision", "queries"],
  properties: {
    result: output.jsonSchema(),
    revision: revisionSchema,
    queries: {
      type: "array",
      items: {
        type: "object",
        additionalProperties: false,
        properties: { name: { type: "string" }, input: {}, value: {} },
        required: ["name", "input", "value"]
      }
    }
  }
});
var Selection = Schema.Union([
  Schema.String,
  Schema.Struct({ name: Schema.String, input: Schema.optional(Schema.Unknown) })
]);
var Invoke = Schema.Struct({
  name: Schema.String,
  input: Schema.optional(Schema.Unknown),
  returnQueries: Schema.optional(Schema.Array(Selection))
});
var SnapshotParams = Schema.Struct({ queries: Schema.optional(Schema.Array(Selection)) });
var taskKey = ({ name, key }) => canonical([name, key]);
var loadingValue = ({
  previous
}) => previous !== undefined && ("value" in previous) ? {
  _tag: "Loading",
  stale: true,
  value: previous.value,
  ..."error" in previous && previous.error !== undefined ? { error: previous.error } : {}
} : { _tag: "Loading", stale: false };
var defineApp = (definition) => {
  const listeners = new Set;
  const subscribe = (listener) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };
  let projections = new Map;
  let visibleState = definition.state.get();
  const asyncSources = new Map;
  for (const [name, query] of Object.entries(definition.queries))
    if (query.kind === "async" && asyncSources.has(query) === false)
      asyncSources.set(query, { id: asyncSources.size, name });
  for (const [name, query] of Object.entries(definition.queries))
    if (query.kind === "projected") {
      for (const [key, source] of Object.entries(query.sources))
        if (asyncSources.has(source) === false)
          asyncSources.set(source, { id: asyncSources.size, name: `${name}.${key}` });
    }
  const sourceErrors = new Map([...asyncSources.keys()].map((query) => [query, query.errors ?? definition.errors]));
  const queryMetadata = new Map(Object.values(definition.queries).map((query) => {
    const errors = query.errors ?? (query.kind === "projected" ? combineErrors(Object.values(query.sources).map((source) => sourceErrors.get(source))) : definition.errors);
    return [
      query,
      {
        errors,
        schema: (query.kind === "async" || query.kind === "projected") && errors !== query.errors ? AsyncValue(query.valueSchema, errors) : query.schema
      }
    ];
  }));
  const commands = { ...definition.commands };
  for (const [query, source] of asyncSources)
    if (query.refetch !== undefined && query.refetch !== "") {
      if (commands[query.refetch] !== undefined)
        throw new ControlError("InvalidInput", `Duplicate generated command: ${query.refetch}`);
      commands[query.refetch] = {
        input: query.input,
        output: TaskRef,
        refetches: source.name,
        description: `Refetch ${source.name}.`,
        run: (ctx, input) => ctx.refetch(query, input)
      };
    }
  if ("tasks" in definition.queries)
    throw new ControlError("InvalidInput", "The tasks query name is reserved");
  const tasks = new Map;
  const latest = new Map;
  const recent = new Map;
  const retainSettled = (task) => {
    recent.set(task.id, task);
    if (recent.size <= 100)
      return;
    const oldest = recent.values().next().value;
    recent.delete(oldest.id);
    if (latest.get(taskKey({ name: oldest.command ?? oldest.name, key: oldest.key })) !== oldest)
      tasks.delete(oldest.id);
  };
  const flights = new Map;
  const overlays = new Map;
  const overlayGroups = new Map;
  const taskOverlays = new Map;
  const isHeld = (owner) => taskOverlays.get(owner.task.id) === owner;
  const refetchParents = new Map;
  let overlayRevision = 0;
  let projectedOverlayRevision = -1;
  let projectedBase = visibleState;
  const asyncCache = new Map;
  const active = new Map;
  const pending = new Set;
  let taskId = 0, revision = 0;
  let disposed = false, commandActive = false, dirty = false;
  let executingCommand;
  let tail = Promise.resolve();
  const taskValues = () => {
    const values = [];
    for (const task of tasks.values())
      if (task.status === "pending" || latest.get(taskKey({ name: task.command ?? task.name, key: task.key })) === task)
        values.push({ ...task });
    return values;
  };
  const projectState = () => {
    const base = definition.state.get();
    if (base !== projectedBase || overlayRevision !== projectedOverlayRevision) {
      let state = base;
      for (const patch of overlays.values())
        state = patch(state);
      visibleState = state;
      projectedBase = base;
      projectedOverlayRevision = overlayRevision;
      definition.state.project?.(state);
    }
  };
  const refresh = (advance = false) => {
    const nextRevision = advance === true ? revision + 1 : revision;
    projectState();
    const state = visibleState;
    const frame = new Map;
    for (const [name, query] of Object.entries(definition.queries))
      if (query.kind !== "async" && query.kind !== "projected")
        frame.set(name, {
          value: parseSync(query.schema, query.select(state)),
          revision: nextRevision
        });
    for (const entry of asyncCache.values()) {
      if (entry.staged !== undefined) {
        let landed;
        while (entry.staged.length !== 0) {
          const next = entry.staged[0];
          let held = false;
          if (next.owners !== undefined) {
            for (const owner of next.owners)
              if (isHeld(owner) === true) {
                held = true;
                break;
              }
          }
          if (held === true)
            break;
          landed = entry.staged.shift().value;
        }
        if (entry.staged.length !== 0) {
          if (landed !== undefined)
            entry.published = loadingValue({ previous: landed });
          continue;
        }
        entry.staged = undefined;
      }
      entry.published = entry.value;
    }
    revision = nextRevision;
    projections = frame;
    for (const listener of listeners)
      listener();
  };
  refresh();
  const unsubscribe = definition.state.subscribeCommits(() => {
    if (commandActive === true) {
      dirty = true;
      return;
    }
    if (disposed === false)
      refresh(true);
  });
  const sourceKey = ({ query, input }) => {
    const source = asyncSources.get(query);
    if (source === undefined)
      throw new ControlError("UnknownOp", "Async source does not belong to this app", -32601);
    return canonical([source.id, input]);
  };
  const sourceEntry = ({
    query,
    input,
    activate = true
  }) => {
    const decoded = parseSync(query.input, input);
    const key = sourceKey({ query, input: decoded });
    if (asyncCache.has(key) === false) {
      if (activate === false) {
        const loading = { _tag: "Loading", stale: false };
        return { value: loading, published: loading, pending: false };
      }
      startFetch({ query, input: decoded });
    }
    return asyncCache.get(key);
  };
  const normalizeSelection = (selection) => {
    const name = typeof selection === "string" ? selection : selection.name;
    const input = typeof selection === "string" ? {} : selection.input ?? {};
    if (name === "tasks") {
      parseSync(Empty, input);
      return { name, input };
    }
    const query = definition.queries[name];
    if (query === undefined)
      throw new ControlError("UnknownOp", name, -32601);
    return {
      name,
      input: parseSync(query.kind === "async" || query.kind === "projected" ? query.input : Empty, input)
    };
  };
  const read = ({
    name,
    input = {},
    activate = true
  }) => {
    if (name === "tasks")
      return { value: taskValues(), revision };
    const query = definition.queries[name];
    if (query === undefined)
      throw new ControlError("UnknownOp", name, -32601);
    if (query.kind === "async")
      return { value: sourceEntry({ query, input, activate }).published, revision };
    if (query.kind === "projected") {
      const decoded = parseSync(query.input, input);
      const entries = Object.entries(query.sources).map(([sourceName, source]) => [sourceName, sourceEntry({ query: source, input: decoded, activate })]);
      const states = Object.fromEntries(entries.map(([sourceName, entry]) => [sourceName, entry.published]));
      return {
        value: parseSync(queryMetadata.get(query).schema, query.project(visibleState, states, decoded)),
        revision
      };
    }
    parseSync(Empty, input);
    return projections.get(name);
  };
  const captureSnapshot = ({
    selections = [...projections.keys()],
    activate
  }) => {
    const selected = selections.map(normalizeSelection);
    for (const { name, input } of selected)
      read({ name, input, activate });
    return {
      revision,
      queries: selected.map(({ name, input }) => ({
        name,
        input,
        value: read({ name, input, activate }).value
      }))
    };
  };
  const snapshot = (selections) => captureSnapshot({ selections, activate: true });
  const peekSnapshot = (selections) => captureSnapshot({ selections, activate: false });
  const reserveTask = ({
    name,
    details = {}
  }) => {
    parseSync(TaskRef, { id: taskId + 1, name });
    const task = { id: ++taskId, name, ...details, status: "pending" };
    const key = taskKey({ name: task.command ?? name, key: task.key });
    const previous = latest.get(key);
    if (previous !== undefined && previous.status !== "pending" && recent.has(previous.id) === false)
      tasks.delete(previous.id);
    tasks.set(task.id, task);
    latest.set(key, task);
    return task;
  };
  const dropOverlay = (scope) => {
    taskOverlays.delete(scope.task.id);
    if (overlays.delete(scope.task.id) === true)
      overlayRevision++;
    if (scope.key !== undefined) {
      const group = overlayGroups.get(scope.key);
      group?.delete(scope.task.id);
      if (group?.size === 0)
        overlayGroups.delete(scope.key);
    }
    if (scope.children !== undefined) {
      for (const id of scope.children) {
        const parents = refetchParents.get(id);
        parents?.delete(scope);
        if (parents?.size === 0)
          refetchParents.delete(id);
      }
      scope.children = undefined;
    }
  };
  const acknowledgeOverlay = (scope) => {
    if (taskOverlays.get(scope.task.id) !== scope)
      return;
    if (scope.key === undefined)
      dropOverlay(scope);
    else {
      const group = overlayGroups.get(scope.key);
      for (const predecessor of group.values())
        if (predecessor.task.id <= scope.task.id)
          dropOverlay(predecessor);
    }
  };
  const releaseSettledOverlays = () => {
    const ready = new Set;
    for (const scope of taskOverlays.values()) {
      if (scope.task.status === "failed")
        dropOverlay(scope);
      else if (scope.task.status === "done" && (scope.children?.size ?? 0) === 0) {
        if (scope.childFailed === true)
          dropOverlay(scope);
        else
          ready.add(scope);
      }
    }
    let removed;
    do {
      removed = false;
      for (const entry of asyncCache.values()) {
        if (entry.staged === undefined)
          continue;
        let blocked = false;
        for (const stage of entry.staged) {
          if (stage.owners === undefined)
            continue;
          for (const owner of stage.owners)
            if (isHeld(owner) === true && ready.has(owner) === false) {
              blocked = true;
              break;
            }
          if (blocked === true) {
            for (const owner of stage.owners)
              if (ready.delete(owner) === true)
                removed = true;
          }
        }
      }
      for (const scope of ready) {
        if (scope.key === undefined)
          continue;
        for (const predecessor of overlayGroups.get(scope.key).values())
          if (predecessor.task.id < scope.task.id && predecessor.task.status === "done" && (predecessor.children?.size ?? 0) === 0 && ready.has(predecessor) === false) {
            ready.delete(scope);
            removed = true;
            break;
          }
      }
    } while (removed === true);
    for (const scope of ready)
      acknowledgeOverlay(scope);
  };
  const runTask = ({
    task,
    work,
    errors,
    onSettled
  }) => {
    let started;
    try {
      started = Promise.resolve(work());
    } catch (error) {
      started = Promise.reject(error);
    }
    const finish = () => {
      pending.delete(completion);
      retainSettled(task);
      const key = taskKey({ name: task.command ?? task.name, key: task.key });
      if (flights.get(key)?.task === task)
        flights.delete(key);
      onSettled?.();
      const parents = refetchParents.get(task.id);
      if (parents !== undefined) {
        refetchParents.delete(task.id);
        for (const parent of parents) {
          parent.children?.delete(task.id);
          if (task.status === "failed")
            parent.childFailed = true;
        }
      }
      releaseSettledOverlays();
      if (commandActive === true)
        dirty = true;
      else if (disposed === false)
        refresh(true);
    };
    const completion = started.then((result) => {
      task.result = result;
      task.status = "done";
      finish();
    }, (error) => {
      if (task.error === undefined || task.error !== error)
        task.error = asyncError(error, errors);
      task.status = "failed";
      finish();
    });
    pending.add(completion);
  };
  const context = {
    state: definition.state,
    task(nameOrWork, work) {
      const name = typeof nameOrWork === "string" ? nameOrWork : executingCommand;
      if (name === undefined || name === "")
        throw new ControlError("InvalidInput", "An unnamed task must start inside a command");
      const task = reserveTask({
        name,
        details: executingCommand !== undefined && executingCommand !== "" ? { command: executingCommand } : {}
      });
      runTask({ task, work: typeof nameOrWork === "string" ? work : nameOrWork });
      return { id: task.id, name: task.name };
    },
    refetch(query, input) {
      return startFetch({ query, input: parseSync(query.input, input), force: true });
    },
    refetchActive() {
      return [...active.values()].map(({ query, input }) => startFetch({ query, input, force: true }));
    }
  };
  const startFetch = ({
    query,
    input,
    force = false
  }) => {
    const key = sourceKey({ query, input });
    const source = asyncSources.get(query);
    let entry = asyncCache.get(key);
    if (entry?.pending === true && force === false)
      return entry.ref;
    const loading = loadingValue({ previous: entry?.value });
    const task = reserveTask({ name: `${source.name}.fetch`, details: { input, key: input } });
    const ref = { id: task.id, name: task.name };
    if (entry?.pending === true) {
      const superseded = entry.ref;
      const parents = refetchParents.get(superseded.id);
      if (parents !== undefined) {
        refetchParents.delete(superseded.id);
        refetchParents.set(task.id, parents);
        for (const parent of parents) {
          parent.children?.delete(superseded.id);
          parent.children?.add(task.id);
        }
      }
    }
    if (entry === undefined || entry.pending === true) {
      entry = {
        value: loading,
        published: entry?.published ?? loading,
        staged: entry?.staged,
        pending: true,
        ref
      };
      asyncCache.set(key, entry);
    } else {
      entry.value = loading;
      entry.pending = true;
      entry.ref = ref;
    }
    if (commandActive === true)
      dirty = true;
    else
      refresh(true);
    const current = entry;
    runTask({
      task,
      work: async () => parse(query.valueSchema, await query.load(input)),
      onSettled: () => {
        if (asyncCache.get(key) !== current || current.ref?.id !== task.id)
          return;
        current.value = task.status === "done" ? { _tag: "Success", stale: false, value: task.result } : ("value" in loading) ? { _tag: "Failure", stale: true, value: loading.value, error: task.error } : { _tag: "Failure", stale: false, error: task.error };
        current.pending = false;
        const owners = refetchParents.get(task.id);
        if (owners !== undefined || current.staged !== undefined)
          (current.staged ??= []).push({ value: current.value, owners });
      },
      errors: sourceErrors.get(query)
    });
    return ref;
  };
  const enqueue = (work) => {
    const execution = tail.then(work);
    tail = execution.then(() => {
      return;
    }, () => {
      return;
    });
    return execution;
  };
  const invoke = async ({
    name,
    input,
    returnQueries = []
  }) => {
    snapshot(returnQueries);
    const command = commands[name];
    if (command === undefined)
      throw new ControlError("UnknownOp", name, -32601);
    const decoded = await parse(command.input ?? Empty, input);
    const slots = "task" in command ? command : undefined;
    const errors = command.errors ?? definition.errors;
    const key = slots?.key?.(decoded);
    const flightKey = taskKey({ name, key });
    const flight = slots?.key !== undefined ? flights.get(flightKey) : undefined;
    const previous = slots?.key !== undefined ? flight?.task ?? latest.get(flightKey) : undefined;
    const sameIntent = previous !== undefined && canonical(previous.input) === canonical(decoded);
    const existing = sameIntent === true && flight?.task.status === "pending" ? flight.task : undefined;
    const task = slots !== undefined && existing === undefined ? reserveTask({
      name,
      details: {
        command: name,
        input: decoded,
        idempotencyKey: sameIntent === true && previous?.status === "failed" && previous.idempotencyKey !== undefined ? previous.idempotencyKey : crypto.randomUUID(),
        ...slots.key !== undefined ? { key } : {}
      }
    }) : existing;
    const settlement = task !== undefined && existing === undefined && slots?.key !== undefined ? Promise.withResolvers() : undefined;
    if (task !== undefined && settlement !== undefined)
      flights.set(flightKey, { task, settled: settlement.promise });
    const overlay = task !== undefined && existing === undefined && slots?.optimistic !== undefined ? {
      task,
      key: slots.key !== undefined ? flightKey : undefined,
      children: undefined,
      childFailed: false
    } : undefined;
    if (task !== undefined && overlay !== undefined) {
      taskOverlays.set(task.id, overlay);
      if (overlay.key !== undefined) {
        let group = overlayGroups.get(overlay.key);
        if (group === undefined) {
          group = new Map;
          overlayGroups.set(overlay.key, group);
        }
        group.set(task.id, overlay);
      }
    }
    return enqueue(async () => {
      let before;
      commandActive = true;
      dirty = false;
      executingCommand = name;
      let value;
      try {
        if (disposed === true)
          throw new ControlError("Disposed", "App is disposed");
        before = definition.state.get();
        if (task !== undefined && overlay !== undefined && slots?.optimistic !== undefined) {
          overlays.set(task.id, slots.optimistic(decoded));
          overlayRevision++;
          projectState();
        }
        value = slots !== undefined ? existing !== undefined ? undefined : await slots.apply?.(context, decoded) : await ("run" in command ? command.run(context, decoded) : undefined);
        value = task !== undefined ? { id: task.id, name: task.name } : await parse(command.output ?? Null, value === undefined ? null : value);
      } catch (error) {
        const structured = asyncError(error, errors);
        try {
          if (task !== undefined && existing === undefined) {
            task.error = structured;
            task.status = "failed";
          }
          throw error instanceof ControlError ? error : new ControlError("CommandFailed", structured.message, -32000, structured);
        } finally {
          if (task !== undefined && existing === undefined) {
            if (flights.get(flightKey)?.task === task)
              flights.delete(flightKey);
            if (overlay !== undefined)
              dropOverlay(overlay);
            retainSettled(task);
            settlement?.resolve();
          }
          commandActive = false;
          executingCommand = undefined;
          if (disposed === false && (dirty !== false || task !== undefined))
            refresh(true);
        }
      }
      if (task !== undefined && existing === undefined && slots !== undefined) {
        let taskFailed = false;
        const taskContext = {
          ...context,
          idempotencyKey: task.idempotencyKey,
          commit: (write) => {
            const activeBefore = commandActive;
            const overlayBefore = overlayRevision;
            if (activeBefore === false)
              dirty = false;
            commandActive = true;
            try {
              write();
              if (overlay !== undefined && taskFailed === false)
                acknowledgeOverlay(overlay);
            } finally {
              commandActive = activeBefore;
            }
            if (activeBefore === false && disposed === false && (dirty === true || overlayRevision !== overlayBefore))
              refresh(true);
          }
        };
        if (overlay !== undefined) {
          const ownRefetch = (ref) => {
            if (taskOverlays.get(task.id) !== overlay || tasks.get(ref.id)?.status !== "pending")
              return ref;
            const children = overlay.children ??= new Set;
            children.add(ref.id);
            let parents = refetchParents.get(ref.id);
            if (parents === undefined) {
              parents = new Set;
              refetchParents.set(ref.id, parents);
            }
            parents.add(overlay);
            return ref;
          };
          taskContext.refetch = (query, queryInput) => ownRefetch(context.refetch(query, queryInput));
          taskContext.refetchActive = () => context.refetchActive().map(ownRefetch);
        }
        runTask({
          task,
          onSettled: settlement?.resolve,
          work: async () => {
            if (flight !== undefined)
              await flight.settled;
            try {
              if (disposed === true)
                throw new ControlError("Disposed", "App is disposed");
              return await slots.task(taskContext, decoded, before);
            } catch (error) {
              taskFailed = true;
              const structured = asyncError(error, errors);
              if (slots.rollback !== undefined && disposed === false)
                await enqueue(async () => {
                  commandActive = true;
                  dirty = false;
                  try {
                    await slots.rollback(taskContext, decoded, before, structured);
                  } finally {
                    commandActive = false;
                    if (disposed === false)
                      refresh(true);
                  }
                });
              task.error = structured;
              throw structured;
            }
          },
          errors
        });
      }
      commandActive = false;
      executingCommand = undefined;
      refresh(true);
      const result = { result: value, ...snapshot(returnQueries) };
      if (task !== undefined && existing === undefined)
        task.receipt = result;
      return result;
    });
  };
  const idle = async (returnQueries = []) => {
    snapshot(returnQueries);
    while (true) {
      const queued = tail;
      await queued;
      await Promise.all(pending);
      if (queued === tail && pending.size === 0)
        break;
    }
    return { ...snapshot(returnQueries), tasks: [...tasks.values()] };
  };

  class AppControl extends Control {
    async call(method, params = {}) {
      if (method === "app.invoke") {
        const options = decode(Invoke, params);
        try {
          const value = await invoke({
            name: options.name,
            input: options.input === undefined ? {} : options.input,
            returnQueries: options.returnQueries
          });
          this.record(method, undefined, params);
          return value;
        } catch (error) {
          this.record(method, error instanceof ControlError ? error.tag : "InternalError", params);
          throw error;
        }
      }
      if (method === "app.snapshot")
        return snapshot(decode(SnapshotParams, params).queries);
      if (method === "app.tasks")
        return { value: [...tasks.values()], revision };
      if (method === "app.idle") {
        const options = decode(Schema.Struct({
          returnQueries: Schema.optional(Schema.Array(Selection)),
          timeoutMs: Schema.optional(Schema.Finite)
        }), params);
        const ms = options.timeoutMs ?? 5000;
        if (Number.isFinite(ms) === false || ms < 0 || ms > 300000)
          throw new ControlError("InvalidInput", "Invalid timeoutMs", -32602);
        const deferred = Promise.withResolvers();
        const timer = setTimeout(() => deferred.reject(new ControlError("NotIdle", "Idle deadline exceeded")), ms);
        idle(options.returnQueries).then(deferred.resolve, deferred.reject).finally(() => clearTimeout(timer));
        return deferred.promise;
      }
      return super.call(method, params);
    }
  }
  const control = new AppControl(definition.identity, definition.warn !== undefined ? { warn: definition.warn } : {});
  for (const feature of [
    "app.idle",
    "returnQueries",
    "app.tasks",
    "app.subscribe",
    "app.snapshot",
    "v3.1"
  ])
    control.feature(feature);
  const observation = control.observe(subscribe);
  for (const [name, query] of Object.entries(definition.queries)) {
    const metadata = queryMetadata.get(query);
    control.query(name, {
      description: description(name, query.schema, query.description, definition.warn),
      ...query.kind === "async" || query.kind === "projected" ? { input: query.input } : {},
      ...metadata.errors !== undefined ? { errors: metadata.errors } : {},
      output: documentSchema(envelope(metadata.schema.jsonSchema()))
    }, (input) => read({ name, input }));
  }
  control.query("tasks", {
    description: "Pending tasks and latest outcome per command and key.",
    output: documentSchema(envelope({ type: "array", items: {} }))
  }, () => read({ name: "tasks" }));
  for (const [name, command] of Object.entries(commands)) {
    control.action(name, {
      description: description(name, command.input ?? Empty, command.description, definition.warn),
      ...command.input !== undefined ? { input: command.input } : {},
      output: receipt("task" in command ? TaskRef : command.output ?? Null),
      ...(command.errors ?? definition.errors) !== undefined ? { errors: command.errors ?? definition.errors } : {},
      ..."task" in command && command.key !== undefined ? { key: true } : {},
      ...command.refetches !== undefined && command.refetches !== "" ? { refetches: command.refetches } : {},
      effect: command.effect ?? "write"
    }, (input) => invoke({ name, input }));
  }
  const subscribeQuery = ({
    name,
    listener,
    input = {}
  }) => {
    const selection = normalizeSelection({ name, input });
    const query = definition.queries[name];
    const sources = query?.kind === "async" ? [query] : query?.kind === "projected" ? Object.values(query.sources) : [];
    const keys = sources.map((source) => {
      const key = sourceKey({ query: source, input: selection.input });
      const entry = active.get(key);
      if (entry !== undefined)
        entry.count++;
      else
        active.set(key, { query: source, input: selection.input, count: 1 });
      sourceEntry({ query: source, input: selection.input });
      return key;
    });
    const stop = subscribe(listener);
    let stopped = false;
    return () => {
      if (stopped === true)
        return;
      stopped = true;
      stop();
      for (const key of keys) {
        const entry = active.get(key);
        if (entry !== undefined && --entry.count === 0)
          active.delete(key);
      }
    };
  };
  const readTasks = (selection) => {
    const task = selection !== undefined ? latest.get(taskKey({ name: selection.command, key: selection.key })) : undefined;
    return {
      value: selection !== undefined ? task !== undefined ? { ...task } : undefined : taskValues(),
      revision
    };
  };
  const tasksQuery = {
    get: readTasks,
    peek: readTasks,
    subscribe
  };
  const queries = Object.assign(Object.fromEntries(Object.keys(definition.queries).map((name) => [
    name,
    {
      get: (input) => read({ name, input }),
      peek: (input) => read({ name, input, activate: false }),
      subscribe: (listener, input) => subscribeQuery({ name, listener, input })
    }
  ])), { tasks: tasksQuery });
  const handles = Object.fromEntries(Object.keys(commands).map((name) => {
    const call = (input, options) => invoke({ name, input, returnQueries: options?.returnQueries });
    return [
      name,
      Object.assign(call, {
        invoke: call,
        task: (key) => tasksQuery.get({ command: name, key }),
        subscribe
      })
    ];
  }));
  return {
    queries,
    commands: handles,
    control,
    idle,
    snapshot,
    peekSnapshot,
    subscribe,
    refetchActive: context.refetchActive,
    watch: (listener, selections) => {
      const selected = selections?.map(normalizeSelection) ?? [...projections.keys()].map((name) => ({ name, input: {} }));
      const stops = selected.map(({ name, input }) => subscribeQuery({ name, listener: () => {}, input }));
      const stop = subscribe(() => listener(snapshot(selected)));
      listener(snapshot(selected));
      return () => {
        stop();
        for (const stopQuery of stops)
          stopQuery();
      };
    },
    dispose: () => {
      disposed = true;
      unsubscribe();
      observation.dispose();
      listeners.clear();
      active.clear();
      overlays.clear();
      overlayGroups.clear();
      taskOverlays.clear();
      refetchParents.clear();
    }
  };
};
var externalStore = (store) => ({
  get: store.getState,
  subscribeCommits: store.subscribe
});
var observable = (get, subscribeCommits) => ({ get, subscribeCommits });
export {
  defineApp,
  externalStore,
  observable
};
