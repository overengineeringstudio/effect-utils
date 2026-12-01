#![allow(unexpected_cfgs)]

use app_control::serde_json::{self, json};
use app_control::{AsyncValue, Fetch, QueryReceipt, app};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Semaphore;

struct Source {
    ready: Semaphore,
    calls: AtomicUsize,
    fail: AtomicBool,
}

impl Source {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ready: Semaphore::new(0),
            calls: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
        })
    }
}

struct Rendered {
    local: usize,
    detail: Arc<Source>,
    count: Arc<Source>,
}

#[app(name = "rendered")]
impl Rendered {
    /// Read server detail.
    #[query(refetch = "reload_detail")]
    fn item_detail(&self, id: String) -> Fetch<String> {
        let source = self.detail.clone();
        Fetch::new(async move {
            source.calls.fetch_add(1, Ordering::SeqCst);
            source.ready.acquire().await.unwrap().forget();
            if source.fail.load(Ordering::SeqCst) {
                return Err(app_control::Error::new("Offline", "detail unavailable"));
            }
            Ok(format!("server:{id}"))
        })
    }

    /// Read server count.
    fn item_count(&self, id: String) -> Fetch<usize> {
        let source = self.count.clone();
        Fetch::new(async move {
            source.calls.fetch_add(1, Ordering::SeqCst);
            source.ready.acquire().await.unwrap().forget();
            Ok(id.len())
        })
    }

    /// Overlay current local state.
    #[query(project = item_detail)]
    fn detail_view(&self, detail: String, id: String) -> String {
        format!("{detail}/{id}/local:{}", self.local)
    }

    /// Join server values with local state.
    #[query(project = [item_detail, item_count])]
    fn combined_view(&self, detail: String, count: usize, id: String) -> String {
        format!("{detail}/{count}/{id}/local:{}", self.local)
    }

    /// Update local state.
    fn set_local(&mut self, local: usize) {
        self.local = local;
    }
}

fn rendered() -> (RenderedApp, Arc<Source>, Arc<Source>) {
    let detail = Source::new();
    let count = Source::new();
    let app = Rendered {
        local: 0,
        detail: detail.clone(),
        count: count.clone(),
    }
    .into_app();
    (app, detail, count)
}

#[tokio::test]
async fn projected_handle_uses_source_cache_and_current_committed_state_even_when_stale() {
    let (app, detail, _) = rendered();
    let receipt: QueryReceipt<AsyncValue<String>> = app.detail_view("one".into()).await.unwrap();
    let loading = serde_json::to_value(receipt).unwrap();
    assert_eq!(loading["value"]["_tag"], "Loading");
    assert_eq!(loading["value"]["stale"], false);
    // A second read shares the source task, rather than creating a projection task.
    app.detail_view("one".into()).await.unwrap();
    detail.ready.add_permits(1);
    app.rpc("app.idle", json!({})).await.unwrap();
    assert_eq!(detail.calls.load(Ordering::SeqCst), 1);
    let committed = app.set_local(7).await.unwrap();
    let view = serde_json::to_value(app.detail_view("one".into()).await.unwrap()).unwrap();
    assert_eq!(view["revision"], committed.revision);
    assert_eq!(view["value"]["_tag"], "Success");
    assert_eq!(view["value"]["value"], "server:one/one/local:7");
    let source = serde_json::to_value(app.item_detail("one".into()).await.unwrap()).unwrap();
    assert_eq!(source["value"]["value"], "server:one");
    app.reload_detail("one".into()).await.unwrap();
    let committed = app.set_local(9).await.unwrap();
    let stale = serde_json::to_value(app.detail_view("one".into()).await.unwrap()).unwrap();
    assert_eq!(stale["revision"], committed.revision);
    assert_eq!(stale["value"]["_tag"], "Loading");
    assert_eq!(stale["value"]["stale"], true);
    assert_eq!(stale["value"]["value"], "server:one/one/local:9");
    detail.fail.store(true, Ordering::SeqCst);
    detail.ready.add_permits(1);
    app.rpc("app.idle", json!({})).await.unwrap();
    let failed = serde_json::to_value(app.detail_view("one".into()).await.unwrap()).unwrap();
    assert_eq!(failed["value"]["_tag"], "Failure");
    assert_eq!(failed["value"]["stale"], true);
    assert_eq!(failed["value"]["value"], "server:one/one/local:9");
    assert_eq!(detail.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn multi_source_projection_hides_injected_values_and_preserves_source_order() {
    let (app, detail, count) = rendered();
    let loading = serde_json::to_value(app.combined_view("one".into()).await.unwrap()).unwrap();
    assert_eq!(loading["value"]["_tag"], "Loading");
    detail.ready.add_permits(1);
    // Another read while either source is pending must deduplicate both tasks.
    app.combined_view("one".into()).await.unwrap();
    count.ready.add_permits(1);
    app.rpc("app.idle", json!({})).await.unwrap();
    let committed = app.set_local(4).await.unwrap();
    let view = serde_json::to_value(app.combined_view("one".into()).await.unwrap()).unwrap();
    assert_eq!(view["revision"], committed.revision);
    assert_eq!(view["value"]["_tag"], "Success");
    assert_eq!(view["value"]["value"], "server:one/3/one/local:4");
    assert_eq!(detail.calls.load(Ordering::SeqCst), 1);
    assert_eq!(count.calls.load(Ordering::SeqCst), 1);
    assert!(
        serde_json::from_value::<RenderedCombinedViewInput>(
            json!({"id":"one", "detail":"forged", "count":99})
        )
        .is_err()
    );
    let error = app
        .rpc(
            "app.query",
            json!({"name":"combinedView", "input":{"id":"one", "detail":"forged"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.tag, "InvalidInput");
    let description = app.rpc("app.describe", json!({})).await.unwrap();
    for name in ["detailView", "combinedView"] {
        let operation = description["ops"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["name"] == name)
            .unwrap();
        assert_eq!(operation["input"]["additionalProperties"], false);
        let properties = operation["input"]["properties"].as_object().unwrap();
        assert_eq!(properties.len(), 1);
        assert!(properties.contains_key("id"));
    }
    let snapshot = serde_json::to_value(app.snapshot().await.unwrap()).unwrap();
    let entries = snapshot["queries"].as_array().unwrap();
    assert!(!entries.iter().any(|entry| entry["name"] == "detailView"));
    assert!(!entries.iter().any(|entry| entry["name"] == "combinedView"));
}
