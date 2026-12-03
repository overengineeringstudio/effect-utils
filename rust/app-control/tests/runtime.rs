use app_control::schemars::JsonSchema;
use app_control::{App, AsyncValue, Control, Error, Fetch, TaskApp, TaskRef};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Notify, Semaphore};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Amount {
    amount: u64,
}

#[tokio::test]
async fn commands_are_atomic_noops_advance_and_invalid_inputs_do_not_mutate() {
    let app = App::new("counter", 0u64)
        .query::<Empty, u64>("count", "Committed count", |s, _| *s)
        .query::<Empty, u64>("double", "Twice count", |s, _| *s * 2)
        .command::<Amount, ()>("add", "Add amount", |s, i, _| {
            *s += i.amount;
            Ok(())
        })
        .build();
    let mut watch = app.watch::<Value>();
    assert_eq!(watch.borrow()["revision"], 0);
    let r = app
        .call(
            "app.invoke",
            json!({"name":"add","input":{"amount":3},"returnQueries":["count","double"]}),
        )
        .await
        .unwrap();
    assert_eq!(r["result"], Value::Null);
    assert_eq!(r["revision"], 1);
    assert_eq!(
        r["queries"][1],
        json!({"name":"double","input":{},"value":6})
    );
    watch.changed().await.unwrap();
    let frame = watch.borrow();
    assert_eq!(
        frame["queries"][0],
        json!({"name":"count","input":{},"value":3})
    );
    assert_eq!(
        frame["queries"][1],
        json!({"name":"double","input":{},"value":6})
    );
    app.call("app.invoke", json!({"name":"add","input":{"amount":0}}))
        .await
        .unwrap();
    assert_eq!(app.snapshot().await.unwrap()["revision"], 2);
    for input in [
        Value::Null,
        json!({"amount":1,"extra":true}),
        json!({"amount":-1}),
    ] {
        assert_eq!(
            app.call("app.invoke", json!({"name":"add","input":input}))
                .await
                .unwrap_err()
                .tag,
            "InvalidInput"
        );
    }
    assert_eq!(
        app.call(
            "app.invoke",
            json!({"name":"add","input":{"amount":100},"returnQueries":["missing"]})
        )
        .await
        .unwrap_err()
        .tag,
        "UnknownOp"
    );
    assert_eq!(app.snapshot().await.unwrap()["queries"][0]["value"], 3);
    let snapshot = app
        .call("app.snapshot", json!({"queries":["count","double"]}))
        .await
        .unwrap();
    assert_eq!(snapshot["revision"], 2);
    assert_eq!(snapshot["queries"][1]["value"], 6);
}

#[tokio::test]
async fn real_future_commits_without_holding_state_lock_and_failure_is_idle_data() {
    let release = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let r = release.clone();
    let s = started.clone();
    let app = App::new("worker", 0u64)
        .errors::<Error>()
        .query::<Empty, u64>("count", "Count", |s, _| *s)
        .command::<Empty, TaskRef>("work", "Start real work", move |state, _, tasks| {
            *state = 1;
            let release = r.clone();
            let started = s.clone();
            Ok(tasks.spawn_with(move |app| async move {
                started.notify_one();
                release.notified().await;
                app.commit(|s| *s = 2).await;
                Err::<(), _>(Error::new("Rejected", "server rejected after rollback"))
            }))
        })
        .build();
    let start = app
        .call(
            "app.invoke",
            json!({"name":"work","returnQueries":["count"]}),
        )
        .await
        .unwrap();
    assert_eq!(start["revision"], 1);
    assert_eq!(start["queries"][0]["value"], 1);
    started.notified().await;
    assert_eq!(
        app.call("app.query", json!({"name":"count"}))
            .await
            .unwrap()["value"],
        1
    );
    assert_eq!(
        app.call("app.idle", json!({"timeoutMs":0}))
            .await
            .unwrap_err()
            .tag,
        "NotIdle"
    );
    release.notify_one();
    let idle = app
        .call("app.idle", json!({"returnQueries":["count"]}))
        .await
        .unwrap();
    assert_eq!(idle["queries"][0]["value"], 2);
    assert_eq!(idle["tasks"][0]["status"], "failed");
    assert_eq!(idle["tasks"][0]["error"]["tag"], "Rejected");
}

#[tokio::test]
async fn async_queries_deduplicate_retain_stale_and_report_failure() {
    let permits = Arc::new(Semaphore::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let gate = permits.clone();
    let count = calls.clone();
    let app = App::new("cache", ())
        .errors::<Error>()
        .async_query::<Amount, String, Error>(
            "detail",
            "Load detail",
            move |_, i| -> Fetch<String> {
                let gate = gate.clone();
                let n = count.fetch_add(1, Ordering::SeqCst);
                Fetch::new(async move {
                    let permit = gate.acquire().await.unwrap();
                    permit.forget();
                    if n == 0 {
                        Ok(format!("detail {}", i.amount))
                    } else {
                        Err(Error::new("Offline", "network unavailable"))
                    }
                })
            },
        )
        .command::<Amount, TaskRef>("refresh", "Refresh detail", |_, i, t| {
            Ok(t.refetch("detail", json!({"amount":i.amount})))
        })
        .build();
    let first = app
        .call("app.query", json!({"name":"detail","input":{"amount":9}}))
        .await
        .unwrap();
    assert_eq!(first["value"], json!({"_tag":"Loading","stale":false}));
    assert_eq!(
        app.call("app.tasks", json!({})).await.unwrap()["value"][0]["name"],
        "detail.fetch"
    );
    app.call("app.query", json!({"name":"detail","input":{"amount":9}}))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    permits.add_permits(1);
    app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(
        app.call("app.query", json!({"name":"detail","input":{"amount":9}}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Success","stale":false,"value":"detail 9"})
    );
    app.call("app.invoke", json!({"name":"refresh","input":{"amount":9}}))
        .await
        .unwrap();
    assert_eq!(
        app.call("app.query", json!({"name":"detail","input":{"amount":9}}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Loading","stale":true,"value":"detail 9"})
    );
    permits.add_permits(1);
    let idle = app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(idle["tasks"][1]["error"]["tag"], "Offline");
    let failed = app
        .call("app.query", json!({"name":"detail","input":{"amount":9}}))
        .await
        .unwrap();
    assert_eq!(
        failed["value"],
        json!({"_tag":"Failure","stale":true,"value":"detail 9","error":{"tag":"Offline","message":"network unavailable"}})
    );
    assert!(app
        .call("app.snapshot", json!({"queries":["detail"]}))
        .await
        .is_err());
}

#[tokio::test]
async fn description_schemas_build_hash_and_typescript_are_derived() {
    let build = || {
        App::new("schema", ())
            .query::<Empty, u64>("count", "Count", |_, _| 0)
            .command::<Empty, ()>("clearAll", "Clear all", |_, _, _| Ok(()))
            .command::<Empty, TaskRef>("startTask", "Start task", |_, _, tasks| {
                Ok(tasks.spawn(async { Ok::<(), Error>(()) }))
            })
            .build()
    };
    let app = build();
    let d = app.call("app.describe", json!({})).await.unwrap();
    assert_eq!(d, build().call("app.describe", json!({})).await.unwrap());
    assert!(d["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("app.snapshot")));
    for op in d["ops"].as_array().unwrap() {
        let validator = jsonschema::validator_for(&op["input"]).unwrap();
        assert!(validator.is_valid(&op["examples"][0]["input"]));
    }
    let clear = d["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "clearAll")
        .unwrap();
    assert_eq!(
        clear["output"]["properties"]["result"],
        json!({"type":"null"})
    );
    let output = jsonschema::validator_for(&clear["output"]).unwrap();
    let receipt = app
        .call(
            "app.invoke",
            json!({"name":"clearAll","returnQueries":["count"]}),
        )
        .await
        .unwrap();
    assert!(
        output.is_valid(&receipt),
        "complete invoke envelope must validate: {receipt}"
    );
    let nullable = serde_json::to_value(app_control::schemars::schema_for!(
        app_control::QueryReceipt<Option<String>>
    ))
    .unwrap();
    let nullable = jsonschema::validator_for(&nullable).unwrap();
    assert!(nullable.is_valid(&json!({"value":null,"revision":0})));
    assert!(
        !nullable.is_valid(&json!({"revision":0})),
        "nullable values remain required envelope fields"
    );
    let task = schema_for_task();
    let validator = jsonschema::validator_for(&task).unwrap();
    assert!(validator.is_valid(&json!({"id":1,"name":"sync"})));
    for v in [
        json!({"id":0,"name":"sync"}),
        json!({"id":1,"name":""}),
        json!({"id":1,"name":"sync","extra":1}),
    ] {
        assert!(!validator.is_valid(&v));
    }
    let ts = app.typescript().await.unwrap();
    assert!(ts.contains("clearAll"));
    assert!(ts.contains("clear_all"));
    assert!(ts.contains("appSnapshot"));
    assert!(ts.contains("app_snapshot"));
    assert!(ts.contains("CountReceipt"));
}
fn schema_for_task() -> Value {
    serde_json::to_value(app_control::schemars::schema_for!(TaskRef)).unwrap()
}

#[test]
fn async_value_is_a_closed_five_state_union() {
    let schema =
        serde_json::to_value(app_control::schemars::schema_for!(AsyncValue<String>)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for value in [
        AsyncValue::Loading,
        AsyncValue::LoadingStale("old".into()),
        AsyncValue::Success("new".into()),
        AsyncValue::Failure(Error::new("Offline", "no")),
        AsyncValue::FailureStale("old".into(), Error::new("Offline", "no")),
    ] {
        let v = serde_json::to_value(&value).unwrap();
        assert!(validator.is_valid(&v));
        assert_eq!(
            serde_json::from_value::<AsyncValue<String>>(v).unwrap(),
            value
        );
    }
    for bad in [
        json!({"_tag":"Loading","stale":true}),
        json!({"_tag":"Success","stale":true,"value":"x"}),
        json!({"_tag":"Loading","stale":false,"value":"x"}),
        json!({"_tag":"Failure","stale":false,"error":{"tag":"X","message":"x"},"extra":true}),
    ] {
        assert!(!validator.is_valid(&bad));
        assert!(serde_json::from_value::<AsyncValue<String>>(bad).is_err());
    }
}

#[tokio::test]
async fn waits_use_values_and_logs_are_bounded_and_tagged() {
    let app = App::new("wait", 0)
        .query::<Empty, i32>("count", "Count", |s, _| *s)
        .command::<Empty, ()>("add", "Add", |s, _, _| {
            *s += 1;
            Ok(())
        })
        .build();
    assert_eq!(app.call("app.wait",json!({"query":"count","predicate":{"pointer":"","op":"equals","value":0},"timeoutMs":0})).await.unwrap()["value"],0);
    assert_eq!(
        app.call(
            "app.wait",
            json!({"query":"count","predicate":{"pointer":"/~2","op":"exists"}})
        )
        .await
        .unwrap_err()
        .tag,
        "InvalidInput"
    );
    for _ in 0..205 {
        app.call("app.query", json!({"name":"count"}))
            .await
            .unwrap();
    }
    app.call("app.query", json!({"name":"missing"}))
        .await
        .unwrap_err();
    let logs = app.call("app.logs", json!({})).await.unwrap();
    assert_eq!(logs.as_array().unwrap().len(), 200);
    assert_eq!(logs[199]["name"], "missing");
    assert_eq!(logs[199]["tag"], "UnknownOp");
}

#[tokio::test]
async fn idle_tracks_child_tasks_and_watch_reports_decoding_errors() {
    let gate = Arc::new(Semaphore::new(0));
    let started = Arc::new(Notify::new());
    let release = gate.clone();
    let child_started = started.clone();
    let app = App::new("tree", 0u64)
        .query::<Empty, u64>("count", "Count", |s, _| *s)
        .command::<Empty, TaskRef>("start", "Start parent", move |_, _, tasks| {
            let gate = release.clone();
            let started = child_started.clone();
            Ok(tasks.spawn_with(move |app| async move {
                app.spawn_with(move |app| async move {
                    started.notify_one();
                    let permit = gate.acquire().await.unwrap();
                    permit.forget();
                    app.commit(|s| *s = 7).await;
                    Ok::<(), Error>(())
                });
                Ok::<(), Error>(())
            }))
        })
        .build();
    let mut invalid_watch = app.watch::<u64>();
    app.call("app.invoke", json!({"name":"start"}))
        .await
        .unwrap();
    assert_eq!(
        invalid_watch.changed().await.unwrap_err().tag,
        "InternalError"
    );
    started.notified().await;
    assert_eq!(
        app.call("app.idle", json!({"timeoutMs":0}))
            .await
            .unwrap_err()
            .tag,
        "NotIdle"
    );
    gate.add_permits(1);
    let idle = app
        .call("app.idle", json!({"returnQueries":["count"]}))
        .await
        .unwrap();
    assert_eq!(idle["tasks"].as_array().unwrap().len(), 2);
    assert!(idle["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["status"] == "done"));
    assert_eq!(idle["queries"][0]["value"], 7);
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "_tag")]
enum RemoteError {
    Rejected { message: String, id: u64 },
}
impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected { message, .. } => f.write_str(message),
        }
    }
}

#[tokio::test]
async fn keyed_tasks_share_references_rollback_before_failure_and_expose_latest_outcomes() {
    let gate = Arc::new(Semaphore::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let release = gate.clone();
    let count = calls.clone();
    let app = App::new("single-flight", 0u64)
        .errors::<RemoteError>()
        .query::<Empty, u64>("count", "Current optimistic value", |s, _| *s)
        .command::<Amount, TaskRef>("save", "Save remotely", move |state, input, tasks| {
            let before = *state;
            *state += input.amount;
            let gate = release.clone();
            let calls = count.clone();
            Ok(tasks
                .keyed(input.amount)
                .rollback(move |state| *state = before)
                .spawn(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    gate.acquire().await.unwrap().forget();
                    Err::<(), _>(RemoteError::Rejected {
                        message: "refused".into(),
                        id: input.amount,
                    })
                }))
        })
        .build();
    let first = app
        .call("app.invoke", json!({"name":"save","input":{"amount":7}}))
        .await
        .unwrap();
    let duplicate = app
        .call("app.invoke", json!({"name":"save","input":{"amount":7}}))
        .await
        .unwrap();
    assert_eq!(first["result"], duplicate["result"]);
    assert_eq!(first["result"]["name"], "save");
    assert_eq!(duplicate["revision"], 2);
    assert_eq!(
        app.call("app.tasks", json!({})).await.unwrap()["value"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let pending = app
        .call("app.query", json!({"name":"tasks"}))
        .await
        .unwrap();
    assert_eq!(pending["value"][0]["key"], 7);
    assert_eq!(
        app.call("app.query", json!({"name":"count"}))
            .await
            .unwrap()["value"],
        7,
        "duplicate optimistic increment is restored before publication"
    );
    assert_eq!(app.task("save", 7).value.unwrap().status, "pending");
    gate.add_permits(1);
    let idle = app
        .call("app.idle", json!({"returnQueries":["count","tasks"]}))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(idle["queries"][0]["value"], 0);
    assert_eq!(idle["queries"][1]["value"][0]["status"], "failed");
    assert_eq!(
        idle["tasks"][0]["error"],
        json!({"tag":"Rejected","message":"refused","data":{"_tag":"Rejected","message":"refused","id":7}})
    );
    assert_eq!(
        Error::from_tagged(Error::new("Offline", "disconnected")),
        Error::new("Offline", "disconnected")
    );
    let structured = Error {
        tag: "Rejected".into(),
        message: "refused".into(),
        data: Some(json!({"_tag":"Rejected","id":7})),
    };
    assert_eq!(
        Error::from_tagged(structured.clone()),
        structured,
        "already-converted errors retain their exact data"
    );
    let next = app
        .call("app.invoke", json!({"name":"save","input":{"amount":7}}))
        .await
        .unwrap();
    assert_ne!(first["result"]["id"], next["result"]["id"]);
    gate.add_permits(1);
    app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(
        app.call("app.query", json!({"name":"tasks"}))
            .await
            .unwrap()["value"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn parameterized_snapshot_invoke_and_idle_use_one_array_shape() {
    let app = App::new("snapshots", 2u64)
        .query::<Amount, u64>("scaled", "Scale committed state", |state, input| {
            state * input.amount
        })
        .command::<Amount, ()>("set", "Replace state", |state, input, _| {
            *state = input.amount;
            Ok(())
        })
        .async_query::<Amount, u64, Error>("remote", "Read remote value", |_, input| {
            Fetch::new(async move { Ok(input.amount) })
        })
        .refetch_command::<Amount>("refresh", "Refresh remote", "remote")
        .build();
    let selections =
        json!([{"name":"scaled","input":{"amount":3}},{"name":"scaled","input":{"amount":4}}]);
    let snapshot = app
        .call("app.snapshot", json!({"queries":selections}))
        .await
        .unwrap();
    assert_eq!(
        snapshot,
        json!({"revision":0,"queries":[{"name":"scaled","input":{"amount":3},"value":6},{"name":"scaled","input":{"amount":4},"value":8}]})
    );
    let receipt = app
        .call(
            "app.invoke",
            json!({"name":"set","input":{"amount":5},"returnQueries":selections}),
        )
        .await
        .unwrap();
    assert_eq!(receipt["queries"][0]["value"], 15);
    assert_eq!(receipt["queries"][1]["value"], 20);
    let idle = app
        .call("app.idle", json!({"returnQueries":selections}))
        .await
        .unwrap();
    assert_eq!(idle["queries"], receipt["queries"]);
    app.call(
        "app.snapshot",
        json!({"queries":[{"name":"remote","input":{"amount":9}}]}),
    )
    .await
    .unwrap();
    let idle = app
        .call(
            "app.idle",
            json!({"returnQueries":[{"name":"remote","input":{"amount":9}}]}),
        )
        .await
        .unwrap();
    assert_eq!(
        idle["queries"][0]["value"],
        json!({"_tag":"Success","stale":false,"value":9})
    );
    let description = app.call("app.describe", json!({})).await.unwrap();
    assert_eq!(
        description["ops"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["name"] == "refresh")
            .unwrap()["refetches"],
        "remote"
    );
}

#[tokio::test]
async fn tagged_fetch_error_data_and_retry_error_survive_the_async_value_schema() {
    let gate = Arc::new(Semaphore::new(0));
    let permits = gate.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let app = App::new("typed-errors", ())
        .async_query::<Empty, u64, RemoteError>("detail", "Load typed detail", move |_, _| {
            let gate = permits.clone();
            let n = count.fetch_add(1, Ordering::SeqCst);
            Fetch::new(async move {
                gate.acquire().await.unwrap().forget();
                if n == 0 {
                    Ok(7)
                } else {
                    Err(RemoteError::Rejected {
                        message: "offline".into(),
                        id: 7,
                    })
                }
            })
        })
        .refetch_command::<Empty>("refresh", "Refresh detail", "detail")
        .build();
    app.call("app.query", json!({"name":"detail"}))
        .await
        .unwrap();
    gate.add_permits(1);
    app.call("app.idle", json!({})).await.unwrap();
    app.call("app.invoke", json!({"name":"refresh"}))
        .await
        .unwrap();
    gate.add_permits(1);
    app.call("app.idle", json!({})).await.unwrap();
    app.call("app.invoke", json!({"name":"refresh"}))
        .await
        .unwrap();
    let retry = app
        .call("app.query", json!({"name":"detail"}))
        .await
        .unwrap();
    assert_eq!(retry["value"]["_tag"], "Loading");
    assert_eq!(retry["value"]["error"]["data"]["id"], 7);
    let value: AsyncValue<u64> = serde_json::from_value(retry["value"].clone()).unwrap();
    assert!(matches!(value, AsyncValue::LoadingStaleError(7, _)));
    let schema = serde_json::to_value(app_control::schemars::schema_for!(AsyncValue<u64>)).unwrap();
    assert!(jsonschema::validator_for(&schema)
        .unwrap()
        .is_valid(&retry["value"]));
    let description = app.call("app.describe", json!({})).await.unwrap();
    let errors = &description["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "detail")
        .unwrap()["errors"];
    assert!(jsonschema::validator_for(errors)
        .unwrap()
        .is_valid(&retry["value"]["error"]["data"]));
    gate.add_permits(1);
    app.call("app.idle", json!({})).await.unwrap();
}

#[test]
fn retry_without_a_previous_success_retains_a_typed_error() {
    let value = AsyncValue::<u64>::LoadingError(Error::new("Unavailable", "Retrying"));
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(
        wire,
        json!({"_tag":"Loading","stale":false,"error":{"tag":"Unavailable","message":"Retrying"}})
    );
    assert_eq!(
        serde_json::from_value::<AsyncValue<u64>>(wire.clone()).unwrap(),
        value
    );
    let schema = serde_json::to_value(app_control::schemars::schema_for!(AsyncValue<u64>)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&wire));
}

#[tokio::test]
async fn successful_children_cannot_mask_a_failed_command_outcome() {
    let app = App::new("tree-outcome", ())
        .errors::<Error>()
        .command::<Empty, TaskRef>("start", "Start parent", |_, _, tasks| {
            Ok(tasks.spawn_with(|app| async move {
                let finished = Arc::new(Notify::new());
                let notify = finished.clone();
                app.spawn(async move {
                    notify.notify_one();
                    Ok::<(), Error>(())
                });
                finished.notified().await;
                Err::<(), Error>(Error::new("ParentRejected", "Parent failed"))
            }))
        })
        .build();
    app.call("app.invoke", json!({"name":"start"}))
        .await
        .unwrap();
    let idle = app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(idle["tasks"].as_array().unwrap().len(), 2);
    let latest = app
        .call("app.query", json!({"name":"tasks"}))
        .await
        .unwrap();
    assert_eq!(latest["value"].as_array().unwrap().len(), 1);
    assert_eq!(latest["value"][0]["error"]["tag"], "ParentRejected");
}

#[tokio::test]
async fn panicking_fetches_settle_the_cache_and_the_task_together() {
    async fn panic_fetch() -> app_control::Result<u64> {
        panic!("loader defect")
    }
    let app = App::new("panicking-fetch", ())
        .async_query::<Empty, u64, Error>("detail", "Detail", |_, _| Fetch::new(panic_fetch()))
        .build();
    app.call("app.query", json!({"name":"detail"}))
        .await
        .unwrap();
    let idle = app
        .call("app.idle", json!({"returnQueries":["detail"]}))
        .await
        .unwrap();
    assert_eq!(idle["queries"][0]["value"]["_tag"], "Failure");
    assert_eq!(idle["queries"][0]["value"]["error"]["tag"], "TaskFailed");
    assert_eq!(idle["tasks"][0]["status"], "failed");
    assert_eq!(
        app.call("app.query", json!({"name":"detail"}))
            .await
            .unwrap()["value"],
        idle["queries"][0]["value"]
    );
}

#[derive(Clone, Default)]
struct Doc {
    title: String,
    labels: Vec<String>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: u64,
    title: String,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Label {
    label: String,
}
#[derive(Debug)]
enum Outcome {
    Succeed,
    Fail,
    Panic,
}
/// One remote call that has started; the test decides its outcome.
struct Started {
    input: String,
    idempotency_key: Option<String>,
    finish: oneshot::Sender<Outcome>,
}
async fn remote(
    started: mpsc::UnboundedSender<Started>,
    app: TaskApp<Doc>,
    input: String,
    commit: impl FnOnce(&mut Doc) + Send,
) -> Result<(), Error> {
    let (finish, outcome) = oneshot::channel();
    started
        .send(Started {
            input,
            idempotency_key: app.idempotency_key().map(str::to_owned),
            finish,
        })
        .expect("test receiver retained");
    match outcome.await.expect("test resolves every started call") {
        Outcome::Succeed => {
            app.commit(commit).await;
            Ok(())
        }
        Outcome::Fail => Err(Error::new("Rejected", "remote rejected")),
        Outcome::Panic => panic!("remote defect"),
    }
}
fn doc_app(started: mpsc::UnboundedSender<Started>) -> Control<Doc> {
    let renames = started.clone();
    App::new("doc", Doc::default())
        .errors::<Error>()
        .query::<Empty, String>("title", "Visible title", |doc, _| doc.title.clone())
        .query::<Empty, Vec<String>>("labels", "Visible labels", |doc, _| doc.labels.clone())
        .command::<Empty, String>("committedTitle", "Title as commands see it", |doc, _, _| {
            Ok(doc.title.clone())
        })
        .command::<Rename, TaskRef>("rename", "Rename remotely", move |_, input, tasks| {
            let title = input.title.clone();
            tasks.optimistic(move |doc: &mut Doc| doc.title = title.clone());
            let started = renames.clone();
            Ok(tasks.keyed(input.id).spawn_with(move |app| {
                let title = input.title;
                remote(started, app, title.clone(), move |doc| doc.title = title)
            }))
        })
        .command::<Label, TaskRef>("label", "Label remotely", move |_, input, tasks| {
            let label = input.label.clone();
            tasks.optimistic(move |doc: &mut Doc| doc.labels.push(label.clone()));
            let started = started.clone();
            Ok(tasks.spawn_with(move |app| {
                let label = input.label;
                remote(started, app, label.clone(), move |doc| {
                    doc.labels.push(label)
                })
            }))
        })
        .build()
}
async fn invoke(app: &Control<Doc>, name: &str, input: Value) -> Value {
    app.call("app.invoke", json!({"name":name,"input":input}))
        .await
        .unwrap()["result"]
        .clone()
}
async fn read(app: &Control<Doc>, name: &str) -> Value {
    app.call("app.query", json!({"name":name})).await.unwrap()["value"].clone()
}
async fn frame_value(app: &Control<Doc>, name: &str) -> Value {
    app.snapshot().await.unwrap()["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap()["value"]
        .clone()
}
async fn next(started: &mut mpsc::UnboundedReceiver<Started>) -> Started {
    tokio::time::timeout(Duration::from_secs(5), started.recv())
        .await
        .expect("a task starts")
        .expect("sender retained")
}
async fn quiet(started: &mut mpsc::UnboundedReceiver<Started>) {
    assert!(
        tokio::time::timeout(Duration::from_millis(20), started.recv())
            .await
            .is_err(),
        "no task may start"
    );
}
fn statuses(idle: &Value) -> Vec<&str> {
    idle["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["status"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn changed_intent_queues_behind_a_failed_predecessor_and_keeps_its_overlay() {
    let (sender, mut started) = mpsc::unbounded_channel();
    let app = doc_app(sender);
    let first = invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    let draft = next(&mut started).await;
    assert_eq!(draft.input, "Draft");
    assert_eq!(read(&app, "title").await, "Draft");
    let second = invoke(&app, "rename", json!({"id":1,"title":"Final"})).await;
    assert_ne!(first["id"], second["id"], "changed input is a new task");
    assert_eq!(
        read(&app, "title").await,
        "Final",
        "changed intent replaces the visible overlay"
    );
    let tasks = app.call("app.tasks", json!({})).await.unwrap();
    assert_eq!(
        statuses(&json!({"tasks":tasks["value"]})),
        ["pending", "pending"]
    );
    assert_eq!(
        app.call("app.idle", json!({"timeoutMs":0}))
            .await
            .unwrap_err()
            .tag,
        "NotIdle",
        "idle counts the queued successor"
    );
    quiet(&mut started).await;
    draft.finish.send(Outcome::Fail).unwrap();
    let fin = next(&mut started).await;
    assert_eq!(fin.input, "Final");
    assert_ne!(fin.idempotency_key, draft.idempotency_key);
    assert_eq!(
        read(&app, "title").await,
        "Final",
        "predecessor failure keeps the successor overlay"
    );
    assert_eq!(invoke(&app, "committedTitle", json!({})).await, "");
    fin.finish.send(Outcome::Succeed).unwrap();
    let idle = app
        .call("app.idle", json!({"returnQueries":["title"]}))
        .await
        .unwrap();
    assert_eq!(statuses(&idle), ["failed", "done"]);
    assert_eq!(idle["queries"][0]["value"], "Final");
    assert_eq!(invoke(&app, "committedTitle", json!({})).await, "Final");
}

#[tokio::test]
async fn successful_predecessor_commits_under_the_pending_successor_overlay() {
    let (sender, mut started) = mpsc::unbounded_channel();
    let app = doc_app(sender);
    invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    let draft = next(&mut started).await;
    invoke(&app, "rename", json!({"id":1,"title":"Final"})).await;
    quiet(&mut started).await;
    draft.finish.send(Outcome::Succeed).unwrap();
    let fin = next(&mut started).await;
    assert_eq!(read(&app, "title").await, "Final");
    assert_eq!(frame_value(&app, "title").await, "Final");
    assert_eq!(invoke(&app, "committedTitle", json!({})).await, "Draft");
    fin.finish.send(Outcome::Fail).unwrap();
    let idle = app
        .call("app.idle", json!({"returnQueries":["title"]}))
        .await
        .unwrap();
    assert_eq!(statuses(&idle), ["done", "failed"]);
    assert_eq!(
        idle["queries"][0]["value"], "Draft",
        "failed successor overlay is removed with its outcome"
    );
}

#[tokio::test]
async fn unrelated_overlays_stack_in_issue_order_and_settle_independently() {
    let (sender, mut started) = mpsc::unbounded_channel();
    let app = doc_app(sender);
    invoke(&app, "label", json!({"label":"x"})).await;
    invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    invoke(&app, "label", json!({"label":"y"})).await;
    let mut calls = BTreeMap::new();
    for _ in 0..3 {
        let call = next(&mut started).await;
        calls.insert(call.input.clone(), call);
    }
    assert_eq!(read(&app, "labels").await, json!(["x", "y"]));
    assert_eq!(frame_value(&app, "labels").await, json!(["x", "y"]));
    assert_eq!(read(&app, "title").await, "Draft");
    calls
        .remove("y")
        .unwrap()
        .finish
        .send(Outcome::Succeed)
        .unwrap();
    // Committed ["y"] with the still-pending "x" overlay replayed on top.
    let replayed = app
        .call(
            "app.wait",
            json!({"query":"labels","predicate":{"pointer":"/0","op":"equals","value":"y"}}),
        )
        .await
        .unwrap();
    assert_eq!(replayed["value"], json!(["y", "x"]));
    assert_eq!(read(&app, "title").await, "Draft");
    calls
        .remove("x")
        .unwrap()
        .finish
        .send(Outcome::Fail)
        .unwrap();
    let settled = app
        .call(
            "app.wait",
            json!({"query":"labels","predicate":{"pointer":"/1","op":"exists","value":false}}),
        )
        .await
        .unwrap();
    assert_eq!(settled["value"], json!(["y"]));
    assert_eq!(
        read(&app, "title").await,
        "Draft",
        "an unrelated failure keeps other overlays"
    );
    calls
        .remove("Draft")
        .unwrap()
        .finish
        .send(Outcome::Succeed)
        .unwrap();
    let idle = app
        .call("app.idle", json!({"returnQueries":["labels","title"]}))
        .await
        .unwrap();
    assert_eq!(idle["queries"][0]["value"], json!(["y"]));
    assert_eq!(idle["queries"][1]["value"], "Draft");
}

#[tokio::test]
async fn identical_intents_join_and_idempotency_keys_follow_intent_outcomes() {
    let (sender, mut started) = mpsc::unbounded_channel();
    let app = doc_app(sender);
    let first = invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    let failed = next(&mut started).await;
    let joined = invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    assert_eq!(first, joined, "identical pending intent joins the flight");
    quiet(&mut started).await;
    assert_eq!(
        app.call("app.tasks", json!({})).await.unwrap()["value"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(failed.idempotency_key.is_some());
    failed.finish.send(Outcome::Fail).unwrap();
    app.call("app.idle", json!({})).await.unwrap();

    let retry = invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    assert_ne!(
        retry["id"], first["id"],
        "reissue after failure is a new task"
    );
    let retried = next(&mut started).await;
    assert_eq!(
        retried.idempotency_key, failed.idempotency_key,
        "identical intent after failure reuses its key"
    );
    retried.finish.send(Outcome::Succeed).unwrap();
    app.call("app.idle", json!({})).await.unwrap();

    invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    let after_success = next(&mut started).await;
    assert_ne!(
        after_success.idempotency_key, retried.idempotency_key,
        "invocation after success is a fresh intent"
    );
    after_success.finish.send(Outcome::Fail).unwrap();
    app.call("app.idle", json!({})).await.unwrap();

    invoke(&app, "rename", json!({"id":1,"title":"Final"})).await;
    let changed = next(&mut started).await;
    assert!(changed.idempotency_key.is_some());
    assert_ne!(
        changed.idempotency_key, after_success.idempotency_key,
        "changed input after failure is a fresh intent"
    );
    changed.finish.send(Outcome::Succeed).unwrap();

    invoke(&app, "label", json!({"label":"x"})).await;
    let unkeyed = next(&mut started).await;
    assert_eq!(unkeyed.idempotency_key, None);
    unkeyed.finish.send(Outcome::Succeed).unwrap();
    app.call("app.idle", json!({})).await.unwrap();
}

#[tokio::test]
async fn panicking_task_removes_its_overlay_with_its_outcome_and_commands_see_committed_state() {
    let (sender, mut started) = mpsc::unbounded_channel();
    let app = doc_app(sender);
    invoke(&app, "rename", json!({"id":1,"title":"Draft"})).await;
    let draft = next(&mut started).await;
    assert_eq!(read(&app, "title").await, "Draft");
    assert_eq!(frame_value(&app, "title").await, "Draft");
    assert_eq!(invoke(&app, "committedTitle", json!({})).await, "");
    draft.finish.send(Outcome::Panic).unwrap();
    let idle = app
        .call("app.idle", json!({"returnQueries":["title"]}))
        .await
        .unwrap();
    assert_eq!(statuses(&idle), ["failed"]);
    assert_eq!(idle["tasks"][0]["error"]["tag"], "TaskFailed");
    assert_eq!(idle["queries"][0]["value"], "");
    assert_eq!(frame_value(&app, "title").await, "");
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[serde(tag = "_tag")]
enum DomainError {
    Missing { message: String },
}
#[allow(dead_code)]
#[derive(JsonSchema)]
struct OtherError {
    reason: String,
}

#[tokio::test]
async fn error_metadata_resolves_overrides_explicit_types_and_app_defaults_in_any_order() {
    let app = App::new("errors", ())
        .operation_errors::<OtherError>("save")
        .command::<Empty, ()>("save", "Save", |_, _, _| Ok(()))
        .command::<Empty, ()>("clear", "Clear", |_, _, _| Ok(()))
        .async_query::<Empty, u64, Error>("defaulted", "Defaulted fetch", |_, _| {
            Fetch::new(async { Ok(1) })
        })
        .async_query::<Empty, u64, RemoteError>("remote", "Typed fetch", |_, _| {
            Fetch::new(async { Ok(1) })
        })
        .async_query::<Empty, u64, RemoteError>("overridden", "Overridden fetch", |_, _| {
            Fetch::new(async { Ok(1) })
        })
        .query::<Empty, u64>("count", "Count", |_, _| 0)
        .fallible_query::<Empty, u64>("strict", "Strict read", |_, _| {
            // Domain data matching the declared DomainError schema keeps its tag.
            Err(Error {
                tag: "Missing".into(),
                message: "nothing stored".into(),
                data: Some(json!({"_tag":"Missing","message":"nothing stored"})),
            })
        })
        .errors::<DomainError>()
        .operation_errors::<OtherError>("overridden")
        .build();
    let description = app.call("app.describe", json!({})).await.unwrap();
    let errors = |name: &str| {
        description["ops"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["name"] == name)
            .unwrap()
            .get("errors")
            .cloned()
    };
    let other = serde_json::to_value(app_control::schemars::schema_for!(OtherError)).unwrap();
    let domain = serde_json::to_value(app_control::schemars::schema_for!(DomainError)).unwrap();
    let remote = serde_json::to_value(app_control::schemars::schema_for!(RemoteError)).unwrap();
    assert_eq!(errors("save"), Some(other.clone()));
    assert_eq!(errors("overridden"), Some(other));
    assert_eq!(errors("clear"), Some(domain.clone()));
    assert_eq!(errors("defaulted"), Some(domain.clone()));
    assert_eq!(errors("strict"), Some(domain));
    assert_eq!(errors("remote"), Some(remote));
    assert_eq!(errors("count"), None);
    let frame = app.snapshot().await.unwrap();
    let names: Vec<_> = frame["queries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].clone())
        .collect();
    assert_eq!(names, [json!("count"), json!("tasks")]);
    assert_eq!(
        app.call("app.query", json!({"name":"strict"}))
            .await
            .unwrap_err()
            .tag,
        "Missing"
    );

    let plain = App::new("plain", ())
        .command::<Empty, ()>("save", "Save", |_, _, _| Ok(()))
        .async_query::<Empty, u64, Error>("detail", "Detail", |_, _| Fetch::new(async { Ok(1) }))
        .build();
    let description = plain.call("app.describe", json!({})).await.unwrap();
    let ops = description["ops"].as_array().unwrap();
    let op = |name: &str| ops.iter().find(|op| op["name"] == name).unwrap();
    assert!(op("save").get("errors").is_none());
    assert!(op("detail").get("errors").is_none());
}
