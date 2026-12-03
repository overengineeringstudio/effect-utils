#![forbid(unsafe_code)]
#![cfg(feature = "tauri")]
use inbox::InboxApp;

/// The same registration works with a native Wry builder supplied by a host.
/// No command list, input type, receipt, or handler is handwritten here.
pub fn register<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    inbox: InboxApp,
) -> tauri::Builder<R> {
    let control = inbox.control();
    builder
        .manage(inbox)
        .plugin(
            tauri::plugin::Builder::<R>::new("app-control")
                .on_drop(move |_| control.shutdown())
                .build(),
        )
        .invoke_handler(inbox::inbox_tauri_handler!())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inbox::Inbox;
    use serde_json::{json, Value};
    use std::time::Duration;
    use tauri::{
        test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime},
        Manager,
    };

    fn query<'a>(frame: &'a Value, name: &str) -> &'a Value {
        &frame["queries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .expect("snapshot query")["value"]
    }

    fn invoke(
        webview: &tauri::WebviewWindow<MockRuntime>,
        command: &str,
        body: Value,
    ) -> Result<Value, Value> {
        get_ipc_response(
            webview,
            tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    #[test]
    fn generated_commands_route_through_real_tauri_ipc_and_shared_core() {
        let app = register(mock_builder(), Inbox::default().into_app())
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let before = invoke(&webview, "app_snapshot", json!({})).unwrap();
        assert_eq!(query(&before, "items").as_array().unwrap().len(), 12);
        let opened = invoke(&webview, "open", json!({"id":"work-01"})).unwrap();
        assert_eq!(opened["result"], Value::Null);
        assert_eq!(opened["revision"], 1);
        let frame = invoke(&webview, "app_snapshot", json!({})).unwrap();
        assert_eq!(query(&frame, "selection")["id"], "work-01");
        assert_eq!(query(&frame, "selection")["unread"], false);
        assert_eq!(query(&frame, "counts")["unreadByFolder"]["work"], 3);
        for entry in frame["queries"].as_array().unwrap() {
            assert_eq!(entry["input"], json!({}));
        }
        let error = invoke(&webview, "set_theme", json!({"theme":"blue"})).unwrap_err();
        assert!(error.is_object() || error.is_string());
        assert_eq!(
            invoke(&webview, "view", json!({})).unwrap()["value"]["theme"],
            "light"
        );
        // Read the same managed handle through its semantic API, not a second store.
        let core = app.state::<InboxApp>();
        let snapshot = tauri::async_runtime::block_on(core.snapshot()).unwrap();
        assert_eq!(snapshot.revision, frame["revision"]);
    }

    #[test]
    fn asynchronous_queries_and_library_owned_overlays_survive_native_command_dispatch() {
        let app = register(mock_builder(), Inbox::default().into_app())
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let loading = invoke(&webview, "item_detail", json!({"id":"work-01"})).unwrap();
        assert_eq!(loading["value"], json!({"_tag":"Loading","stale":false}));
        let core = app.state::<InboxApp>();
        let description =
            tauri::async_runtime::block_on(core.rpc("app.describe", json!({}))).unwrap();
        let operations = description["ops"].as_array().unwrap();
        assert_eq!(
            operations
                .iter()
                .find(|op| op["name"] == "starRemote")
                .unwrap()["errors"]["title"],
            "InboxError"
        );
        assert_eq!(
            operations
                .iter()
                .find(|op| op["name"] == "itemDetail")
                .unwrap()["errors"]["title"],
            "DetailError"
        );
        tauri::async_runtime::block_on(core.rpc("app.idle", json!({}))).unwrap();
        assert_eq!(
            invoke(&webview, "item_detail", json!({"id":"work-01"})).unwrap()["value"]["_tag"],
            "Success"
        );
        assert_eq!(
            invoke(&webview, "detail_view", json!({"id":"work-01"})).unwrap()["value"]["value"]
                ["starred"],
            false
        );
        assert_eq!(
            invoke(&webview, "detail_view", json!({"id":"work-03"})).unwrap()["value"]["_tag"],
            "Loading"
        );
        tauri::async_runtime::block_on(core.rpc("app.idle", json!({}))).unwrap();
        let started = invoke(
            &webview,
            "star_remote",
            json!({"id":"work-03","starred":true}),
        )
        .unwrap();
        assert_eq!(started["result"]["name"], "starRemote");
        assert_eq!(
            invoke(&webview, "stars", json!({})).unwrap()["value"]["work-03"],
            true
        );
        let optimistic = invoke(&webview, "detail_view", json!({"id":"work-03"})).unwrap();
        assert_eq!(optimistic["revision"], started["revision"]);
        assert_eq!(optimistic["value"]["value"]["starred"], true);
        assert_eq!(
            invoke(&webview, "item_detail", json!({"id":"work-03"})).unwrap()["value"]["value"]
                ["starred"],
            false
        );
        let idle = tauri::async_runtime::block_on(
            core.rpc("app.idle", json!({"returnQueries":["stars"]})),
        )
        .unwrap();
        assert_eq!(query(&idle, "stars")["work-03"], false);
        assert!(idle["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["error"]["tag"] == "RemoteRejected"));
        let rendered = invoke(&webview, "detail_view", json!({"id":"work-03"})).unwrap();
        assert_eq!(rendered["revision"], idle["revision"]);
        assert_eq!(rendered["value"]["value"]["starred"], false);
    }

    /// Window visibility is a presentation fact: the application owns its tasks and polls
    /// until an explicit shutdown, which a native host performs at its true exit.
    #[test]
    fn hiding_the_window_leaves_app_tasks_and_polls_running_until_shutdown() {
        let app = register(mock_builder(), Inbox::default().into_app())
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let core = app.state::<InboxApp>();
        let control = core.control();
        let started = invoke(&webview, "sync", json!({})).unwrap();
        assert_eq!(started["result"]["name"], "sync");
        // Polls spawn on the runtime that also drives Tauri commands.
        tauri::async_runtime::block_on(async {
            control.poll("sync", json!({}), Duration::from_millis(5))
        })
        .unwrap();
        webview.hide().unwrap();
        let tasks = tauri::async_runtime::block_on(core.rpc("app.tasks", json!({}))).unwrap();
        assert!(tasks["value"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| { task["id"] == started["result"]["id"] && task["status"] == "pending" }));
        // Batch 1 is the hidden-window delivery of the explicit sync; batch 2 only exists
        // when a later poll tick started new work after it settled.
        let synced = tauri::async_runtime::block_on(core.rpc(
            "app.wait",
            json!({"query":"view","predicate":{"pointer":"/syncBatch","op":"gte","value":2},"timeoutMs":10000}),
        ))
        .unwrap();
        assert!(synced["value"]["syncBatch"].as_u64().unwrap() >= 2);

        control.shutdown();
        let error = tauri::async_runtime::block_on(core.rpc("app.invoke", json!({"name":"sync"})))
            .unwrap_err();
        assert_eq!(error.tag, "InstanceDisconnected");
        let tasks = tauri::async_runtime::block_on(core.rpc("app.tasks", json!({}))).unwrap();
        assert!(tasks["value"]
            .as_array()
            .unwrap()
            .iter()
            .all(|task| task["status"] != "pending"));
        // A tick already running on another worker at shutdown may still log once.
        std::thread::sleep(Duration::from_millis(20));
        let logs = tauri::async_runtime::block_on(core.rpc("app.logs", json!({}))).unwrap();
        let since = logs.as_array().unwrap().last().unwrap()["sequence"].clone();
        std::thread::sleep(Duration::from_millis(50));
        let later =
            tauri::async_runtime::block_on(core.rpc("app.logs", json!({"since":since}))).unwrap();
        assert!(later
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["method"] != "app.invoke"));
    }
}
