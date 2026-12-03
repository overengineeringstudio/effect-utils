// GENERATED — DO NOT EDIT. Source: app-control runtime operation schemas.
// machineVersion: dev-7062396f8d67
export type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export type ArchiveInput = { "from": "list" | "detail"; "id": string };
export type ArchiveReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type CountsInput = {  };
export type CountsReceipt = { "revision": number; "value": { "filters": { "all": number; "archived": number; "unread": number }; "total": number; "unreadByFolder": { "personal": number; "work": number } } };
export type DetailViewInput = { "id": string };
export type DetailViewReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Success"; "stale": false; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } }) };
export type DismissToastInput = {  };
export type DismissToastReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type ItemDetailInput = { "id": string };
export type ItemDetailReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Success"; "stale": false; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } }) };
export type ItemsInput = {  };
export type ItemsReceipt = { "revision": number; "value": Array<{ "archived": boolean; "createdAt": string; "folder": "work" | "personal"; "id": string; "title": string; "unread": boolean }> };
export type MarkUnreadInput = { "id": string };
export type MarkUnreadReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type OpenInput = { "id": string };
export type OpenReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type ProbeQueryFailureInput = { "mode": "undeclared" | "invalid-data" };
export type ProbeQueryFailureReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Success"; "stale": false; "value": { "body": string; "id": string; "starred": boolean } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "body": string; "id": string; "starred": boolean } }) };
export type ProbeRefetchServerInput = { "key": string };
export type ProbeRefetchServerReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type ProbeReleaseInput = { "call": number; "channel": "save" | "fetch"; "key": string; "ok": boolean };
export type ProbeReleaseReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type ProbeReleaseBatchInput = { "keys": Array<string>; "releases": Array<{ "call": number; "channel": "save" | "fetch"; "key": string; "ok": boolean }>; "taskIds": Array<number> };
export type ProbeReleaseBatchReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type ProbeSaveInput = { "key": string; "refetch": boolean; "value": string };
export type ProbeSaveReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type ProbeSavePairInput = { "key": string; "otherKey": string; "value": string };
export type ProbeSavePairReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type ProbeServerInput = { "key": string };
export type ProbeServerReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "key": string; "values": Array<string> } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "key": string; "values": Array<string> } } | { "_tag": "Success"; "stale": false; "value": { "key": string; "values": Array<string> } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "key": string; "values": Array<string> } }) };
export type ProbeStateInput = {  };
export type ProbeStateReceipt = { "revision": number; "value": { "attempts": Array<{ "idempotencyKey": string; "key": string; "value": string }>; "values": {  } & Record<string, Array<string>> } };
export type ProbeTaskFailureInput = { "mode": "undeclared" | "invalid-data" };
export type ProbeTaskFailureReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type ProbeTaskOutcomeInput = { "taskId": number };
export type ProbeTaskOutcomeReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "status": "done" | "failed" } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "status": "done" | "failed" } } | { "_tag": "Success"; "stale": false; "value": { "status": "done" | "failed" } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "status": "done" | "failed" } }) };
export type ProbeViewInput = { "key": string };
export type ProbeViewReceipt = { "revision": number; "value": ({ "_tag": "Loading"; "stale": false } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Loading"; "stale": true; "value": { "key": string; "values": Array<string> } } | { "_tag": "Loading"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "key": string; "values": Array<string> } } | { "_tag": "Success"; "stale": false; "value": { "key": string; "values": Array<string> } } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": false } | { "_tag": "Failure"; "error": { "data"?: unknown; "message": string; "tag": string }; "stale": true; "value": { "key": string; "values": Array<string> } }) };
export type RefetchDetailInput = { "id": string };
export type RefetchDetailReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type SelectionInput = {  };
export type SelectionReceipt = { "revision": number; "value": ({ "archived": boolean; "createdAt": string; "folder": "work" | "personal"; "id": string; "title": string; "unread": boolean } | null) };
export type SetDensityInput = { "density": "comfortable" | "compact" };
export type SetDensityReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type SetFilterInput = { "filter": "all" | "unread" | "archived" };
export type SetFilterReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type SetFolderInput = { "folder": "all" | "work" | "personal" };
export type SetFolderReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type SetSettingsOpenInput = { "open": boolean };
export type SetSettingsOpenReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type SetThemeInput = { "theme": "light" | "dark" };
export type SetThemeReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type StarRemoteInput = { "id": string; "starred": boolean };
export type StarRemoteReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type StarsInput = {  };
export type StarsReceipt = { "revision": number; "value": {  } & Record<string, boolean> };
export type SyncInput = {  };
export type SyncReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": { "id": number; "name": string }; "revision": number };
export type UnarchiveInput = { "id": string };
export type UnarchiveReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type UndoInput = {  };
export type UndoReceipt = { "queries"?: Array<{ "input": unknown; "name": string; "value": unknown }> | null; "result": null; "revision": number };
export type ViewInput = {  };
export type ViewReceipt = { "revision": number; "value": { "density": "comfortable" | "compact"; "filter": "all" | "unread" | "archived"; "folder": "all" | "work" | "personal"; "selectedId"?: string | null; "settingsOpen": boolean; "syncBatch": number; "syncError"?: string | null; "syncStatus": string; "theme": "light" | "dark"; "toast"?: string | null } };
export type TasksInput = {  };
export type TasksReceipt = { "revision": number; "value": Array<{ "error"?: ({ "data"?: unknown; "message": string; "tag": string } | null); "id": number; "input"?: unknown; "key"?: unknown; "name": string; "result"?: unknown; "status": string }> };
export type SnapshotEntry =
  | { name: "counts"; input: CountsInput; value: CountsReceipt['value'] }
  | { name: "detailView"; input: DetailViewInput; value: DetailViewReceipt['value'] }
  | { name: "itemDetail"; input: ItemDetailInput; value: ItemDetailReceipt['value'] }
  | { name: "items"; input: ItemsInput; value: ItemsReceipt['value'] }
  | { name: "probeQueryFailure"; input: ProbeQueryFailureInput; value: ProbeQueryFailureReceipt['value'] }
  | { name: "probeServer"; input: ProbeServerInput; value: ProbeServerReceipt['value'] }
  | { name: "probeState"; input: ProbeStateInput; value: ProbeStateReceipt['value'] }
  | { name: "probeTaskOutcome"; input: ProbeTaskOutcomeInput; value: ProbeTaskOutcomeReceipt['value'] }
  | { name: "probeView"; input: ProbeViewInput; value: ProbeViewReceipt['value'] }
  | { name: "selection"; input: SelectionInput; value: SelectionReceipt['value'] }
  | { name: "stars"; input: StarsInput; value: StarsReceipt['value'] }
  | { name: "view"; input: ViewInput; value: ViewReceipt['value'] }
  | { name: 'tasks'; input: TasksInput; value: TasksReceipt['value'] };
export type AppFrame = { revision: number; queries: SnapshotEntry[] };
export function makeCommands(invoke: Invoke) { return {
  "archive": (input: ArchiveInput): Promise<ArchiveReceipt> => invoke<ArchiveReceipt>("archive", input),
  "counts": (): Promise<CountsReceipt> => invoke<CountsReceipt>("counts"),
  "detailView": (input: DetailViewInput): Promise<DetailViewReceipt> => invoke<DetailViewReceipt>("detail_view", input),
  "dismissToast": (): Promise<DismissToastReceipt> => invoke<DismissToastReceipt>("dismiss_toast"),
  "itemDetail": (input: ItemDetailInput): Promise<ItemDetailReceipt> => invoke<ItemDetailReceipt>("item_detail", input),
  "items": (): Promise<ItemsReceipt> => invoke<ItemsReceipt>("items"),
  "markUnread": (input: MarkUnreadInput): Promise<MarkUnreadReceipt> => invoke<MarkUnreadReceipt>("mark_unread", input),
  "open": (input: OpenInput): Promise<OpenReceipt> => invoke<OpenReceipt>("open", input),
  "probeQueryFailure": (input: ProbeQueryFailureInput): Promise<ProbeQueryFailureReceipt> => invoke<ProbeQueryFailureReceipt>("probe_query_failure", input),
  "probeRefetchServer": (input: ProbeRefetchServerInput): Promise<ProbeRefetchServerReceipt> => invoke<ProbeRefetchServerReceipt>("probe_refetch_server", input),
  "probeRelease": (input: ProbeReleaseInput): Promise<ProbeReleaseReceipt> => invoke<ProbeReleaseReceipt>("probe_release", input),
  "probeReleaseBatch": (input: ProbeReleaseBatchInput): Promise<ProbeReleaseBatchReceipt> => invoke<ProbeReleaseBatchReceipt>("probe_release_batch", input),
  "probeSave": (input: ProbeSaveInput): Promise<ProbeSaveReceipt> => invoke<ProbeSaveReceipt>("probe_save", input),
  "probeSavePair": (input: ProbeSavePairInput): Promise<ProbeSavePairReceipt> => invoke<ProbeSavePairReceipt>("probe_save_pair", input),
  "probeServer": (input: ProbeServerInput): Promise<ProbeServerReceipt> => invoke<ProbeServerReceipt>("probe_server", input),
  "probeState": (): Promise<ProbeStateReceipt> => invoke<ProbeStateReceipt>("probe_state"),
  "probeTaskFailure": (input: ProbeTaskFailureInput): Promise<ProbeTaskFailureReceipt> => invoke<ProbeTaskFailureReceipt>("probe_task_failure", input),
  "probeTaskOutcome": (input: ProbeTaskOutcomeInput): Promise<ProbeTaskOutcomeReceipt> => invoke<ProbeTaskOutcomeReceipt>("probe_task_outcome", input),
  "probeView": (input: ProbeViewInput): Promise<ProbeViewReceipt> => invoke<ProbeViewReceipt>("probe_view", input),
  "refetchDetail": (input: RefetchDetailInput): Promise<RefetchDetailReceipt> => invoke<RefetchDetailReceipt>("refetch_detail", input),
  "selection": (): Promise<SelectionReceipt> => invoke<SelectionReceipt>("selection"),
  "setDensity": (input: SetDensityInput): Promise<SetDensityReceipt> => invoke<SetDensityReceipt>("set_density", input),
  "setFilter": (input: SetFilterInput): Promise<SetFilterReceipt> => invoke<SetFilterReceipt>("set_filter", input),
  "setFolder": (input: SetFolderInput): Promise<SetFolderReceipt> => invoke<SetFolderReceipt>("set_folder", input),
  "setSettingsOpen": (input: SetSettingsOpenInput): Promise<SetSettingsOpenReceipt> => invoke<SetSettingsOpenReceipt>("set_settings_open", input),
  "setTheme": (input: SetThemeInput): Promise<SetThemeReceipt> => invoke<SetThemeReceipt>("set_theme", input),
  "starRemote": (input: StarRemoteInput): Promise<StarRemoteReceipt> => invoke<StarRemoteReceipt>("star_remote", input),
  "stars": (): Promise<StarsReceipt> => invoke<StarsReceipt>("stars"),
  "sync": (): Promise<SyncReceipt> => invoke<SyncReceipt>("sync"),
  "unarchive": (input: UnarchiveInput): Promise<UnarchiveReceipt> => invoke<UnarchiveReceipt>("unarchive", input),
  "undo": (): Promise<UndoReceipt> => invoke<UndoReceipt>("undo"),
  "view": (): Promise<ViewReceipt> => invoke<ViewReceipt>("view"),
  appSnapshot: (): Promise<AppFrame> => invoke<AppFrame>('app_snapshot'),
}; }
