use app_control::{App, TaskRef};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize, app_control::schemars::JsonSchema)]
struct Empty {}

#[tokio::test]
async fn subscriptions_survive_history_eviction_and_do_not_own_the_application() {
    let app = App::new("outcomes", ())
        .command::<Empty, TaskRef>("work", "Immediately completed work", |_, _, tasks| {
            Ok(tasks.spawn(async { Ok::<(), app_control::Error>(()) }))
        })
        .build();
    let first = app
        .call("app.invoke", json!({"name":"work"}))
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let observer = app.task_observer();
    let waiting = observer.wait(first);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    app.call("app.idle", json!({})).await.unwrap();
    for _ in 0..101 {
        app.call("app.invoke", json!({"name":"work"}))
            .await
            .unwrap();
        app.call("app.idle", json!({})).await.unwrap();
    }
    let history = app.call("app.tasks", json!({})).await.unwrap();
    assert!(history["value"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["id"] != first));
    let outcome = waiting.await.unwrap();
    assert_eq!(outcome.id, first);
    assert_eq!(outcome.status, "done");
    app.shutdown();
    drop(app);
    tokio::task::yield_now().await;
    assert_eq!(
        observer.wait(first).await.unwrap_err().tag,
        "InstanceDisconnected"
    );
}
