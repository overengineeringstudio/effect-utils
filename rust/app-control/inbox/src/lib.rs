#![forbid(unsafe_code)]
use app_control::{Fetch, TaskRef, Tasks};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Folder {
    All,
    Work,
    Personal,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ItemFolder {
    Work,
    Personal,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Filter {
    All,
    Unread,
    Archived,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Comfortable,
    Compact,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    List,
    Detail,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub folder: ItemFolder,
    pub unread: bool,
    pub archived: bool,
    pub created_at: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub folder: Folder,
    pub filter: Filter,
    pub selected_id: Option<String>,
    pub toast: Option<String>,
    pub settings_open: bool,
    pub theme: Theme,
    pub density: Density,
    pub sync_status: String,
    pub sync_error: Option<String>,
    pub sync_batch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Badges {
    pub work: usize,
    pub personal: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Filters {
    pub all: usize,
    pub unread: usize,
    pub archived: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub total: usize,
    pub unread_by_folder: Badges,
    pub filters: Filters,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Detail {
    pub id: String,
    pub body: String,
    pub starred: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "_tag")]
pub enum DetailError {
    ItemNotFound { message: String, id: String },
}
impl std::fmt::Display for DetailError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ItemNotFound { message, .. } => formatter.write_str(message),
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "_tag")]
enum StarError {
    RemoteRejected { message: String, id: String },
    ItemNotFound { message: String, id: String },
}
impl std::fmt::Display for StarError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RemoteRejected { message, .. } | Self::ItemNotFound { message, .. } => {
                formatter.write_str(message)
            }
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteConfig {
    latency_ms: u64,
    star_failure_id: String,
    star_failure: app_control::Error,
}

struct FakeServer {
    details: BTreeMap<String, Detail>,
    config: RemoteConfig,
}
impl Default for FakeServer {
    fn default() -> Self {
        let details: Vec<Detail> =
            serde_json::from_str(include_str!("../fixtures/details.json")).expect("detail fixture");
        Self {
            details: details.into_iter().map(|d| (d.id.clone(), d)).collect(),
            config: serde_json::from_str(include_str!("../fixtures/remote.json"))
                .expect("remote fixture"),
        }
    }
}
impl FakeServer {
    async fn detail(server: Arc<Mutex<Self>>, id: String) -> Result<Detail, DetailError> {
        let latency = server.lock().await.config.latency_ms;
        tokio::time::sleep(Duration::from_millis(latency)).await;
        server
            .lock()
            .await
            .details
            .get(&id)
            .cloned()
            .ok_or_else(|| DetailError::ItemNotFound {
                message: format!("No detail for {id}"),
                id,
            })
    }
    async fn star(server: Arc<Mutex<Self>>, id: String, starred: bool) -> Result<(), StarError> {
        let latency = server.lock().await.config.latency_ms;
        tokio::time::sleep(Duration::from_millis(latency)).await;
        let mut server = server.lock().await;
        if id == server.config.star_failure_id {
            return Err(StarError::RemoteRejected {
                message: server.config.star_failure.message.clone(),
                id,
            });
        }
        let item = server
            .details
            .get_mut(&id)
            .ok_or_else(|| StarError::ItemNotFound {
                message: format!("No detail for {id}"),
                id,
            })?;
        item.starred = starred;
        Ok(())
    }
}

/// The fields and unwrapped methods never escape into UI modules.
pub struct Inbox {
    items: Vec<Item>,
    view: View,
    badges: Badges,
    unread_count: usize,
    undo: Vec<String>,
    stars: BTreeMap<String, bool>,
    server: Arc<Mutex<FakeServer>>,
}
impl Default for Inbox {
    fn default() -> Self {
        let items: Vec<Item> =
            serde_json::from_str(include_str!("../fixtures/seed.json")).expect("seed fixture");
        let stars = items.iter().map(|i| (i.id.clone(), false)).collect();
        Self {
            items,
            stars,
            view: View {
                folder: Folder::All,
                filter: Filter::All,
                selected_id: None,
                toast: None,
                settings_open: false,
                theme: Theme::Light,
                density: Density::Comfortable,
                sync_status: "idle".into(),
                sync_error: None,
                sync_batch: 0,
            },
            badges: Badges {
                work: 4,
                personal: 3,
            },
            unread_count: 7,
            undo: Vec::new(),
            server: Arc::new(Mutex::new(FakeServer::default())),
        }
    }
}
impl Inbox {
    fn folder_items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| match self.view.folder {
            Folder::All => true,
            Folder::Work => i.folder == ItemFolder::Work,
            Folder::Personal => i.folder == ItemFolder::Personal,
        })
    }
    fn refresh_unread(&mut self) {
        self.unread_count = self
            .folder_items()
            .filter(|i| i.unread && !i.archived)
            .count();
    }
    fn refresh_badges(&mut self) {
        self.badges = Badges {
            work: self
                .items
                .iter()
                .filter(|i| i.folder == ItemFolder::Work && i.unread && !i.archived)
                .count(),
            personal: self
                .items
                .iter()
                .filter(|i| i.folder == ItemFolder::Personal && i.unread && !i.archived)
                .count(),
        };
    }
    fn refresh(&mut self) {
        self.refresh_unread();
        self.refresh_badges();
    }
    fn deliver(&mut self, batch: u64) {
        let mut items: Vec<Item> =
            serde_json::from_str(include_str!("../fixtures/sync-seed.json")).expect("sync fixture");
        if batch > 1 {
            for i in &mut items {
                i.id = format!("{}-batch-{batch}", i.id);
            }
        }
        self.items.extend(items);
        self.view.sync_status = "idle".into();
        self.view.sync_batch = batch;
        // Seeded bug: sync refreshes badges, not the unread filter projection.
        self.refresh_badges();
    }
}

#[app_control::app(name = "inbox")]
impl Inbox {
    /// Visible inbox rows, including the selected folder and filter.
    fn items(&self) -> Vec<Item> {
        self.folder_items()
            .filter(|i| match self.view.filter {
                Filter::Archived => i.archived,
                Filter::Unread => !i.archived && i.unread,
                Filter::All => !i.archived,
            })
            .cloned()
            .collect()
    }
    /// The open detail item, retained when archived.
    fn selection(&self) -> Option<Item> {
        self.items
            .iter()
            .find(|i| Some(&i.id) == self.view.selected_id.as_ref())
            .cloned()
    }
    /// Rendered folder badges and cached filter counts.
    fn counts(&self) -> Counts {
        Counts {
            total: self.items.len(),
            unread_by_folder: self.badges.clone(),
            filters: Filters {
                all: self.folder_items().filter(|i| !i.archived).count(),
                unread: self.unread_count,
                archived: self.folder_items().filter(|i| i.archived).count(),
            },
        }
    }
    /// Rendered navigation, settings and sync status.
    fn view(&self) -> View {
        self.view.clone()
    }
    /// Optimistic local stars, separate from the server-detail cache.
    fn stars(&self) -> BTreeMap<String, bool> {
        self.stars.clone()
    }
    /// Fetch server detail without blocking the committed app state.
    #[query(refetch = "refetch_detail")]
    fn item_detail(&self, id: String) -> Fetch<Detail, DetailError> {
        let server = self.server.clone();
        Fetch::new(async move { FakeServer::detail(server, id).await })
    }
    /// Rendered server detail with the committed optimistic star overlay.
    #[query(project = item_detail)]
    fn detail_view(&self, mut detail: Detail, id: String) -> Detail {
        detail.starred = self.stars.get(&id).copied().unwrap_or(detail.starred);
        detail
    }
    /// Open an item and mark it read.
    fn open(&mut self, id: String) {
        self.view.selected_id = Some(id.clone());
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.unread = false;
        }
        self.refresh();
    }
    /// Mark an item unread without closing detail.
    fn mark_unread(&mut self, id: String) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.unread = true;
        }
        self.refresh();
    }
    /// Archive from list or detail and offer undo.
    fn archive(&mut self, id: String, from: Source) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id && !i.archived) {
            i.archived = true;
            self.view.toast = Some(format!("Archived “{}”", i.title));
            self.undo.push(id);
            self.refresh_unread();
            // Seeded bug: detail archive leaves the unread folder badge stale.
            if from == Source::List {
                self.refresh_badges();
            }
        }
    }
    /// Restore an archived item and remove its queued undo entry.
    fn unarchive(&mut self, id: String) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.archived = false;
        }
        self.undo.retain(|queued| *queued != id);
        self.refresh();
    }
    /// Undo the oldest queued archive, despite the latest-item toast.
    fn undo(&mut self) {
        if !self.undo.is_empty() {
            let id = self.undo.remove(0);
            if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
                i.archived = false;
            }
            self.view.toast = None;
            self.refresh();
        }
    }
    /// Dismiss the toast and clear undo history.
    fn dismiss_toast(&mut self) {
        self.view.toast = None;
        self.undo.clear();
    }
    /// Select a folder while retaining the current filter.
    fn set_folder(&mut self, folder: Folder) {
        self.view.folder = folder;
        self.refresh_unread();
    }
    /// Select a filter and refresh its cached unread count.
    fn set_filter(&mut self, filter: Filter) {
        self.view.filter = filter;
        self.refresh_unread();
    }
    /// Set the appearance theme.
    fn set_theme(&mut self, theme: Theme) {
        self.view.theme = theme;
    }
    /// Set the rendered row density.
    fn set_density(&mut self, density: Density) {
        self.view.density = density;
    }
    /// Open or close settings.
    fn set_settings_open(&mut self, open: bool) {
        self.view.settings_open = open;
    }
    /// Fetch another inbox batch as tracked background work.
    fn sync(&mut self, tasks: &mut Tasks<Self>) -> TaskRef {
        self.view.sync_status = "syncing".into();
        self.view.sync_error = None;
        let batch = self.view.sync_batch + 1;
        tasks.keyed("sync").spawn_with(move |app| async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            app.commit(move |s| s.deliver(batch)).await;
            Ok::<(), app_control::Error>(())
        })
    }
    /// Optimistically star an item; restore its prior value on server rejection.
    fn star_remote(&mut self, id: String, starred: bool, tasks: &mut Tasks<Self>) -> TaskRef {
        let previous = self.stars.insert(id.clone(), starred);
        let server = self.server.clone();
        let key = id.clone();
        tasks
            .keyed(&key)
            .rollback(move |state| {
                if let Some(previous) = previous {
                    state.stars.insert(key, previous);
                } else {
                    state.stars.remove(&key);
                }
            })
            .spawn(async move { FakeServer::star(server, id, starred).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn typed_handles_keep_the_three_seeded_bugs() {
        let app = Inbox::default().into_app();
        app.open("work-01".into()).await.unwrap();
        app.mark_unread("work-01".into()).await.unwrap();
        app.archive("work-01".into(), Source::Detail).await.unwrap();
        let counts = app.counts().await.unwrap();
        assert_eq!(counts.value.unread_by_folder.work, 4);
        assert_eq!(counts.value.filters.unread, 6);
        assert_eq!(app.items().await.unwrap().value.len(), 11);
        app.unarchive("work-01".into()).await.unwrap();
        app.dismiss_toast().await.unwrap();
        app.archive("work-01".into(), Source::List).await.unwrap();
        app.archive("work-02".into(), Source::List).await.unwrap();
        assert!(
            app.view()
                .await
                .unwrap()
                .value
                .toast
                .unwrap()
                .contains("Review proposal")
        );
        app.undo().await.unwrap();
        let items = app.items().await.unwrap().value;
        assert!(items.iter().any(|i| i.id == "work-01"));
        assert!(!items.iter().any(|i| i.id == "work-02"));
        app.unarchive("work-02".into()).await.unwrap();
        app.set_filter(Filter::Unread).await.unwrap();
        app.sync().await.unwrap();
        app.rpc("app.idle", json!({})).await.unwrap();
        assert_eq!(app.items().await.unwrap().value.len(), 10);
        assert_eq!(app.counts().await.unwrap().value.filters.unread, 7);
        app.set_filter(Filter::All).await.unwrap();
        app.set_filter(Filter::Unread).await.unwrap();
        assert_eq!(app.counts().await.unwrap().value.filters.unread, 10);
    }

    #[tokio::test]
    async fn one_command_one_revision_and_watch_frame() {
        let app = Inbox::default().into_app();
        let mut frames = app.watch();
        let before = frames.borrow().revision;
        let receipt = app.set_theme(Theme::Dark).await.unwrap();
        frames.changed().await.unwrap();
        let frame = frames.borrow();
        assert_eq!(receipt.revision, before + 1);
        assert_eq!(frame.revision, receipt.revision);
        let view = frame
            .queries
            .iter()
            .find(|entry| entry.name == "view")
            .unwrap();
        assert_eq!(view.input, json!({}));
        assert_eq!(view.value["theme"], "dark");
    }

    #[tokio::test]
    async fn async_cache_and_optimistic_rollback_are_shared() {
        let app = Inbox::default().into_app();
        let loading = app.item_detail("work-01".into()).await.unwrap();
        assert_eq!(
            serde_json::to_value(loading.value).unwrap(),
            json!({"_tag":"Loading","stale":false})
        );
        app.rpc("app.idle", json!({})).await.unwrap();
        let success =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(success["value"]["starred"], false);
        app.star_remote("work-01".into(), true).await.unwrap();
        app.star_remote("work-03".into(), true).await.unwrap();
        assert_eq!(app.stars().await.unwrap().value["work-03"], true);
        let idle = app.rpc("app.idle", json!({})).await.unwrap();
        assert!(
            idle["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["status"] == "failed" && t["error"]["tag"] == "RemoteRejected")
        );
        let stars = app.stars().await.unwrap().value;
        assert!(stars["work-01"]);
        assert!(!stars["work-03"]);
        app.refetch_detail("work-01".into()).await.unwrap();
        let loading =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(loading["_tag"], "Loading");
        assert_eq!(loading["stale"], true);
        assert_eq!(loading["value"]["starred"], false);
        app.rpc("app.idle", json!({})).await.unwrap();
        let success =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(success["value"]["starred"], true);
    }

    #[tokio::test]
    async fn failed_revalidation_retains_the_last_success() {
        let inbox = Inbox::default();
        let server = inbox.server.clone();
        let app = inbox.into_app();
        app.item_detail("work-01".into()).await.unwrap();
        app.rpc("app.idle", json!({})).await.unwrap();
        server.lock().await.details.remove("work-01");
        app.refetch_detail("work-01".into()).await.unwrap();
        let idle = app.rpc("app.idle", json!({})).await.unwrap();
        let failure =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(failure["_tag"], "Failure");
        assert_eq!(failure["stale"], true);
        assert_eq!(failure["value"]["id"], "work-01");
        assert_eq!(failure["error"]["tag"], "ItemNotFound");
        assert!(
            idle["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|task| task["status"] == "failed")
        );
        assert_eq!(
            serde_json::to_value(app.detail_view("work-01".into()).await.unwrap().value).unwrap(),
            failure
        );
        app.refetch_detail("work-01".into()).await.unwrap();
        let retrying =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(retrying["_tag"], "Loading");
        assert_eq!(retrying["stale"], true);
        assert_eq!(retrying["value"], failure["value"]);
        assert_eq!(retrying["error"], failure["error"]);
        assert_eq!(
            serde_json::to_value(app.detail_view("work-01".into()).await.unwrap().value).unwrap(),
            retrying
        );
        app.rpc("app.idle", json!({})).await.unwrap();
    }

    #[tokio::test]
    async fn rendered_detail_reuses_the_cache_and_projects_at_commit_revision() {
        let app = Inbox::default().into_app();
        let initial = app.detail_view("work-01".into()).await.unwrap();
        assert_eq!(
            serde_json::to_value(initial.value).unwrap(),
            json!({"_tag":"Loading","stale":false})
        );
        app.item_detail("work-01".into()).await.unwrap();
        let tasks = app.rpc("app.tasks", json!({})).await.unwrap();
        assert_eq!(tasks["value"].as_array().unwrap().len(), 1);
        assert_eq!(tasks["value"][0]["name"], "itemDetail.fetch");
        app.rpc("app.idle", json!({})).await.unwrap();
        let command = app.star_remote("work-01".into(), true).await.unwrap();
        let rendered = app.detail_view("work-01".into()).await.unwrap();
        assert_eq!(rendered.revision, command.revision);
        let rendered = serde_json::to_value(rendered.value).unwrap();
        assert_eq!(rendered["value"]["starred"], true);
        let diagnostic =
            serde_json::to_value(app.item_detail("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(diagnostic["value"]["starred"], false);
        app.rpc("app.idle", json!({})).await.unwrap();
        app.refetch_detail("work-01".into()).await.unwrap();
        let rendered =
            serde_json::to_value(app.detail_view("work-01".into()).await.unwrap().value).unwrap();
        assert_eq!(rendered["_tag"], "Loading");
        assert_eq!(rendered["stale"], true);
        assert_eq!(rendered["value"]["starred"], true);
        app.rpc("app.idle", json!({})).await.unwrap();
        app.detail_view("work-03".into()).await.unwrap();
        app.rpc("app.idle", json!({})).await.unwrap();
        let command = app.star_remote("work-03".into(), true).await.unwrap();
        let rendered = app.detail_view("work-03".into()).await.unwrap();
        assert_eq!(rendered.revision, command.revision);
        assert_eq!(
            serde_json::to_value(rendered.value).unwrap()["value"]["starred"],
            true
        );
        let idle = app.rpc("app.idle", json!({})).await.unwrap();
        let rolled_back = app.detail_view("work-03".into()).await.unwrap();
        assert_eq!(rolled_back.revision, idle["revision"].as_u64().unwrap());
        assert_eq!(
            serde_json::to_value(rolled_back.value).unwrap()["value"]["starred"],
            false
        );
        app.detail_view("missing".into()).await.unwrap();
        app.rpc("app.idle", json!({})).await.unwrap();
        let missing = app.detail_view("missing".into()).await.unwrap();
        assert_eq!(
            serde_json::to_value(missing.value).unwrap(),
            json!({"_tag":"Failure","stale":false,"error":{"tag":"ItemNotFound","message":"No detail for missing","data":{"_tag":"ItemNotFound","message":"No detail for missing","id":"missing"}}})
        );
    }

    #[tokio::test]
    async fn keyed_commands_share_work_and_rollback_before_failure() {
        let app = Inbox::default().into_app();
        let first = app.star_remote("work-03".into(), true).await.unwrap();
        let duplicate = app.star_remote("work-03".into(), false).await.unwrap();
        assert_eq!(
            serde_json::to_value(first.result).unwrap(),
            serde_json::to_value(duplicate.result).unwrap()
        );
        assert!(app.stars().await.unwrap().value["work-03"]);
        let pending = app.rpc("app.tasks", json!({})).await.unwrap();
        assert_eq!(pending["value"].as_array().unwrap().len(), 1);
        assert_eq!(pending["value"][0]["key"], "work-03");
        let idle = app
            .rpc("app.idle", json!({"returnQueries":["stars"]}))
            .await
            .unwrap();
        assert_eq!(idle["queries"][0]["value"]["work-03"], false);
        assert_eq!(
            idle["tasks"][0]["error"]["data"],
            json!({
                "_tag":"RemoteRejected","message":"Star rejected for work-03","id":"work-03"
            })
        );
        let next = app.star_remote("work-03".into(), true).await.unwrap();
        assert_ne!(
            serde_json::to_value(next.result).unwrap()["id"],
            pending["value"][0]["id"]
        );
        app.rpc("app.idle", json!({})).await.unwrap();
    }

    #[tokio::test]
    async fn parameterized_frames_preserve_inputs_and_optimistic_projection() {
        let app = Inbox::default().into_app();
        let queries = json!(["stars",
            {"name":"itemDetail","input":{"id":"work-01"}},
            {"name":"itemDetail","input":{"id":"work-02"}},
            {"name":"detailView","input":{"id":"work-01"}}
        ]);
        let initial = app
            .rpc("app.snapshot", json!({"queries":queries}))
            .await
            .unwrap();
        assert_eq!(initial["queries"].as_array().unwrap().len(), 4);
        assert_eq!(initial["queries"][1]["input"], json!({"id":"work-01"}));
        assert_eq!(initial["queries"][2]["input"], json!({"id":"work-02"}));
        assert_eq!(initial["queries"][1]["value"]["_tag"], "Loading");
        let loaded = app
            .rpc("app.idle", json!({"returnQueries":queries}))
            .await
            .unwrap();
        assert_eq!(loaded["queries"][1]["value"]["value"]["id"], "work-01");
        assert_eq!(loaded["queries"][2]["value"]["value"]["id"], "work-02");
        let receipt = app.rpc("app.invoke", json!({
            "name":"starRemote","input":{"id":"work-01","starred":true},"returnQueries":queries
        })).await.unwrap();
        assert_eq!(receipt["queries"][1]["value"]["value"]["starred"], false);
        assert_eq!(receipt["queries"][3]["value"]["value"]["starred"], true);
        let snapshot = app
            .rpc("app.snapshot", json!({"queries":queries}))
            .await
            .unwrap();
        assert_eq!(snapshot["revision"], receipt["revision"]);
        assert_eq!(snapshot["queries"], receipt["queries"]);
        app.rpc("app.idle", json!({})).await.unwrap();
    }

    #[tokio::test]
    async fn overlapping_poll_ticks_share_the_pending_sync_batch() {
        let app = Inbox::default().into_app();
        let first = app.sync().await.unwrap();
        let duplicate = app.sync().await.unwrap();
        assert_eq!(first.result, duplicate.result);
        app.rpc("app.idle", json!({})).await.unwrap();
        assert_eq!(app.items().await.unwrap().value.len(), 17);
    }
}
