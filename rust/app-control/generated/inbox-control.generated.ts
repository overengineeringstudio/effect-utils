// GENERATED — DO NOT EDIT. Source: app-control runtime operation schemas.
// machineVersion: dev-7fff8b8e318c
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
export type TasksReceipt = { "revision": number; "value": Array<{ "error"?: ({ "data"?: unknown; "message": string; "tag": string } | null); "id": number; "key"?: unknown; "name": string; "status": string }> };
export type SnapshotEntry =
  | { name: "counts"; input: CountsInput; value: CountsReceipt['value'] }
  | { name: "detailView"; input: DetailViewInput; value: DetailViewReceipt['value'] }
  | { name: "itemDetail"; input: ItemDetailInput; value: ItemDetailReceipt['value'] }
  | { name: "items"; input: ItemsInput; value: ItemsReceipt['value'] }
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
