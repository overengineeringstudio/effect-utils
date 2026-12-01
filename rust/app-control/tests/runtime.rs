use app_control::schemars::JsonSchema;
use app_control::{App, AsyncValue, Error, Fetch, TaskRef};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{Notify, Semaphore};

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
        .query::<Empty, u64>("count", "Count", |s, _| *s)
        .command::<Empty, TaskRef>("work", "Start real work", move |state, _, tasks| {
            *state = 1;
            let release = r.clone();
            let started = s.clone();
            Ok(tasks.spawn_with(move |app| async move {
                started.notify_one();
                release.notified().await;
                app.commit(|s| *s = 2).await;
                Err(Error::new("Rejected", "server rejected after rollback"))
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
    assert!(
        app.call("app.snapshot", json!({"queries":["detail"]}))
            .await
            .is_err()
    );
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
    assert!(
        d["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("app.snapshot"))
    );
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
    assert!(
        idle["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] == "done")
    );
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
                    Err(RemoteError::Rejected {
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
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&retry["value"])
    );
    let description = app.call("app.describe", json!({})).await.unwrap();
    let errors = &description["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "detail")
        .unwrap()["errors"];
    assert!(
        jsonschema::validator_for(errors)
            .unwrap()
            .is_valid(&retry["value"]["error"]["data"])
    );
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
    assert_eq!(idle["queries"][0]["value"]["error"]["tag"], "InternalError");
    assert_eq!(idle["tasks"][0]["status"], "failed");
    assert_eq!(
        app.call("app.query", json!({"name":"detail"}))
            .await
            .unwrap()["value"],
        idle["queries"][0]["value"]
    );
}
