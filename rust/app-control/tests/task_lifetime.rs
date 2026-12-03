//! Task lifetime contracts: overlays retained through child refetches, declared error
//! normalization, bounded task history and explicit application shutdown.
use app_control::schemars::JsonSchema;
use app_control::{App, Control, Error, Fetch, TaskRef};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Notify};

const WAIT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Title {
    title: String,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Amount {
    amount: u64,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Gate {
    gated: bool,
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
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "_tag")]
enum QuotaError {
    Quota { message: String },
}
impl std::fmt::Display for QuotaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Quota { message } => f.write_str(message),
        }
    }
}

async fn invoke<S: Send + 'static>(app: &Control<S>, name: &str, input: Value) -> Value {
    app.call("app.invoke", json!({"name":name,"input":input}))
        .await
        .unwrap()["result"]
        .clone()
}
async fn tasks<S: Send + 'static>(app: &Control<S>) -> Vec<Value> {
    app.call("app.tasks", json!({})).await.unwrap()["value"]
        .as_array()
        .unwrap()
        .clone()
}
fn find<'a>(tasks: &'a [Value], id: &Value) -> Option<&'a Value> {
    tasks.iter().find(|task| task["id"] == *id)
}
/// Re-checks the raw task list after every published frame; no sleeps.
async fn until<S: Send + 'static>(app: &Control<S>, done: impl Fn(&[Value]) -> bool) {
    let mut frames = app.watch::<Value>();
    loop {
        if done(&tasks(app).await) {
            return;
        }
        tokio::time::timeout(WAIT, frames.changed())
            .await
            .expect("task progress within bound")
            .unwrap();
    }
}
/// A task has settled once it is no longer pending (or already evicted from history).
async fn settle<S: Send + 'static>(app: &Control<S>, task: &Value) {
    let id = task["id"].clone();
    until(app, |tasks| {
        find(tasks, &id).map_or(true, |task| task["status"] != "pending")
    })
    .await;
}
async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("work starts within bound")
        .expect("sender retained")
}

#[derive(Clone, Default)]
struct Doc {
    /// Optimistic title not yet confirmed by the server; never committed by the task.
    title: Option<String>,
}
type Load = oneshot::Sender<Result<(), RemoteError>>;

fn refetch_app(
    loads: mpsc::UnboundedSender<Load>,
    saves: mpsc::UnboundedSender<oneshot::Sender<()>>,
) -> Control<Doc> {
    let server = Arc::new(Mutex::new("v1".to_owned()));
    let reader = server.clone();
    App::new("refetch", Doc::default())
        // The query's own error type must win over this unrelated app default.
        .errors::<QuotaError>()
        .query::<Empty, Option<String>>("pending", "Unconfirmed title", |doc, _| doc.title.clone())
        .async_query::<Empty, String, RemoteError>(
            "remote",
            "Server title",
            move |_, _| -> Fetch<String, RemoteError> {
                let server = reader.clone();
                let loads = loads.clone();
                Fetch::new(async move {
                    let (reply, outcome) = oneshot::channel();
                    loads.send(reply).expect("test receives loads");
                    outcome.await.expect("test answers every load")?;
                    let title = server.lock().unwrap().clone();
                    Ok(title)
                })
            },
        )
        .command::<Title, TaskRef>("rename", "Rename on the server", move |_, input, tasks| {
            let title = input.title.clone();
            tasks.optimistic(move |doc: &mut Doc| doc.title = Some(title.clone()));
            let server = server.clone();
            let saves = saves.clone();
            Ok(tasks.keyed("document").spawn_with(move |app| async move {
                let (ack, saved) = oneshot::channel();
                saves.send(ack).expect("test receives saves");
                saved.await.expect("test acknowledges every save");
                *server.lock().unwrap() = input.title;
                // The server result arrives only through the cache; base state stays untouched.
                app.refetch("remote", json!({}))?;
                Ok::<(), Error>(())
            }))
        })
        .build()
}

#[tokio::test]
async fn successor_refetch_releases_its_predecessor_when_the_shared_query_lands() {
    let (load_tx, mut loads) = mpsc::unbounded_channel();
    let (save_tx, mut saves) = mpsc::unbounded_channel();
    let app = refetch_app(load_tx, save_tx);
    let (_, predecessor_load, _) = rename_until_child_pending(&app, &mut loads, &mut saves).await;
    let successor = invoke(&app, "rename", json!({"title":"v3"})).await;
    next(&mut saves).await.send(()).unwrap();
    let successor_load = next(&mut loads).await;
    settle(&app, &successor).await;
    successor_load.send(Ok(())).unwrap();
    until(&app, |tasks| {
        tasks
            .iter()
            .filter(|task| task["name"] == "remote.fetch" && task["status"] == "pending")
            .count()
            == 1
    })
    .await;
    let covered = app
        .call("app.snapshot", json!({"queries":["pending","remote"]}))
        .await
        .unwrap();
    assert_eq!(covered["queries"][0]["value"], Value::Null);
    assert_eq!(covered["queries"][1]["value"]["value"], "v3");
    predecessor_load.send(Ok(())).unwrap();
    let settled = app
        .call("app.idle", json!({"returnQueries":["pending","remote"]}))
        .await
        .unwrap();
    assert_eq!(settled["queries"][0]["value"], Value::Null);
    assert_eq!(
        settled["queries"][1]["value"],
        json!({"_tag":"Success","stale":false,"value":"v3"})
    );
    app.shutdown();
}

#[tokio::test]
async fn same_key_accumulating_overlays_rebase_in_the_authoritative_commit_revision() {
    #[derive(Clone, Default)]
    struct List(Vec<String>, u64);
    let (started, mut starts) = mpsc::unbounded_channel();
    let app = App::new("accumulating", List::default())
        .query::<Empty, Vec<String>>("items", "Visible items", |state, _| state.0.clone())
        .command::<Title, TaskRef>("append", "Append an item", move |_, input, tasks| {
            let optimistic = input.title.clone();
            tasks.optimistic(move |state: &mut List| state.0.push(optimistic.clone()));
            let started = started.clone();
            Ok(tasks.keyed("items").spawn_with(move |app| async move {
                app.write(|state| state.1 += 1).await;
                let (release, released) = oneshot::channel();
                started.send(release).unwrap();
                released.await.unwrap();
                app.commit(move |state| state.0.push(input.title)).await;
                Ok::<(), Error>(())
            }))
        })
        .build();
    invoke(&app, "append", json!({"title":"a"})).await;
    let first = next(&mut starts).await;
    invoke(&app, "append", json!({"title":"b"})).await;
    assert_eq!(
        app.call("app.query", json!({"name":"items"}))
            .await
            .unwrap()["value"],
        json!(["a", "b"])
    );
    first.send(()).unwrap();
    let second = next(&mut starts).await;
    assert_eq!(
        app.call("app.query", json!({"name":"items"}))
            .await
            .unwrap()["value"],
        json!(["a", "b"])
    );
    second.send(()).unwrap();
    let done = app
        .call("app.idle", json!({"returnQueries":["items"]}))
        .await
        .unwrap();
    assert_eq!(done["queries"][0]["value"], json!(["a", "b"]));
    app.shutdown();
}

/// Drives a rename up to the point where the command task is done and its child refetch
/// is in flight. Returns the parent reference, the pending load and the frame revision.
async fn rename_until_child_pending(
    app: &Control<Doc>,
    loads: &mut mpsc::UnboundedReceiver<Load>,
    saves: &mut mpsc::UnboundedReceiver<oneshot::Sender<()>>,
) -> (Value, Load, u64) {
    app.call("app.query", json!({"name":"remote"}))
        .await
        .unwrap();
    next(loads).await.send(Ok(())).unwrap();
    let warm = app
        .call("app.idle", json!({"returnQueries":["pending","remote"]}))
        .await
        .unwrap();
    assert_eq!(warm["queries"][0]["value"], Value::Null);
    assert_eq!(
        warm["queries"][1]["value"],
        json!({"_tag":"Success","stale":false,"value":"v1"})
    );

    let parent = invoke(app, "rename", json!({"title":"v2"})).await;
    let ack = next(saves).await;
    assert_eq!(
        app.call("app.query", json!({"name":"pending"}))
            .await
            .unwrap()["value"],
        "v2"
    );
    ack.send(()).unwrap();
    let load = next(loads).await;
    let id = parent["id"].clone();
    until(app, |tasks| {
        find(tasks, &id).is_some_and(|task| task["status"] == "done")
    })
    .await;

    let child = tasks(app).await;
    let child = child
        .iter()
        .find(|task| task["name"] == "remote.fetch" && task["status"] == "pending")
        .expect("child refetch is tracked while pending");
    assert_ne!(child["id"], parent["id"]);
    let frame = app
        .call("app.snapshot", json!({"queries":["pending","remote"]}))
        .await
        .unwrap();
    assert_eq!(
        frame["queries"][0]["value"], "v2",
        "the overlay outlives its settled command task while the child refetch runs"
    );
    assert_eq!(
        frame["queries"][1]["value"],
        json!({"_tag":"Loading","stale":true,"value":"v1"})
    );
    assert_eq!(
        app.call("app.idle", json!({"timeoutMs":0}))
            .await
            .unwrap_err()
            .tag,
        "NotIdle"
    );
    (parent, load, frame["revision"].as_u64().unwrap())
}

#[tokio::test]
async fn overlay_survives_its_command_until_the_child_refetch_lands_in_the_same_revision() {
    let (load_tx, mut loads) = mpsc::unbounded_channel();
    let (save_tx, mut saves) = mpsc::unbounded_channel();
    let app = refetch_app(load_tx, save_tx);
    let (parent, load, revision) = rename_until_child_pending(&app, &mut loads, &mut saves).await;
    load.send(Ok(())).unwrap();
    let landed = app
        .call("app.idle", json!({"returnQueries":["pending","remote"]}))
        .await
        .unwrap();
    assert_eq!(
        landed["revision"],
        revision + 1,
        "cache landing and overlay removal publish one revision; no stale-cache frame between"
    );
    assert_eq!(landed["queries"][0]["value"], Value::Null);
    assert_eq!(
        landed["queries"][1]["value"],
        json!({"_tag":"Success","stale":false,"value":"v2"})
    );
    let all = tasks(&app).await;
    assert_eq!(find(&all, &parent["id"]).unwrap()["status"], "done");
    assert!(all
        .iter()
        .filter(|task| task["name"] == "remote.fetch")
        .all(|task| task["status"] == "done"));
}

#[tokio::test]
async fn failed_child_refetch_drops_the_overlay_with_its_own_typed_query_failure() {
    let (load_tx, mut loads) = mpsc::unbounded_channel();
    let (save_tx, mut saves) = mpsc::unbounded_channel();
    let app = refetch_app(load_tx, save_tx);
    let (parent, load, revision) = rename_until_child_pending(&app, &mut loads, &mut saves).await;
    load.send(Err(RemoteError::Rejected {
        message: "stale".into(),
        id: 2,
    }))
    .unwrap();
    let settled = app
        .call("app.idle", json!({"returnQueries":["pending","remote"]}))
        .await
        .unwrap();
    let error = json!({"tag":"Rejected","message":"stale","data":{"_tag":"Rejected","message":"stale","id":2}});
    assert_eq!(
        settled["revision"],
        revision + 1,
        "overlay removal and the failure outcome are one revision"
    );
    assert_eq!(settled["queries"][0]["value"], Value::Null);
    assert_eq!(
        settled["queries"][1]["value"],
        json!({"_tag":"Failure","stale":true,"value":"v1","error":error})
    );
    let all = tasks(&app).await;
    assert_eq!(
        find(&all, &parent["id"]).unwrap()["status"],
        "done",
        "the command task settled with its server call"
    );
    let child = all
        .iter()
        .rev()
        .find(|task| task["name"] == "remote.fetch")
        .unwrap();
    assert_eq!(child["status"], "failed");
    assert_eq!(child["error"], error);
}

#[tokio::test]
async fn undeclared_errors_become_task_failed_and_declared_schemas_preserve_domain_errors() {
    fn build(declare: impl FnOnce(App<()>) -> App<()>) -> Control<()> {
        declare(App::new("errors", ()))
            .command::<Empty, TaskRef>("reject", "Generic rejection", |_, _, tasks| {
                Ok(tasks
                    .spawn(async { Err::<(), Error>(Error::new("Rejected", "remote rejected")) }))
            })
            .command::<Empty, TaskRef>("domain", "Domain rejection", |_, _, tasks| {
                Ok(tasks.spawn(async {
                    Err::<(), RemoteError>(RemoteError::Rejected {
                        message: "refused".into(),
                        id: 7,
                    })
                }))
            })
            .command::<Empty, TaskRef>("quota", "Quota rejection", |_, _, tasks| {
                Ok(tasks.spawn(async {
                    Err::<(), QuotaError>(QuotaError::Quota {
                        message: "over".into(),
                    })
                }))
            })
            .command::<Empty, TaskRef>("override", "Override rejection", |_, _, tasks| {
                Ok(tasks.spawn(async {
                    Err::<(), RemoteError>(RemoteError::Rejected {
                        message: "refused".into(),
                        id: 8,
                    })
                }))
            })
            .operation_errors::<RemoteError>("override")
            .async_query::<Empty, u64, Error>("detail", "Defaulted fetch", |_, _| {
                Fetch::new(async { Err(Error::new("Offline", "network unavailable")) })
            })
            .async_query::<Empty, u64, RemoteError>("remote", "Typed fetch", |_, _| {
                Fetch::new(async {
                    Err(RemoteError::Rejected {
                        message: "gone".into(),
                        id: 9,
                    })
                })
            })
            .build()
    }
    async fn outcomes(app: &Control<()>) -> (Value, Value, Value, Value, Value, Value) {
        let mut refs = Vec::new();
        for name in ["reject", "domain", "quota", "override"] {
            refs.push(invoke(app, name, json!({})).await);
        }
        for name in ["detail", "remote"] {
            app.call("app.query", json!({"name":name})).await.unwrap();
        }
        let idle = app
            .call("app.idle", json!({"returnQueries":["detail","remote"]}))
            .await
            .unwrap();
        let all = tasks(app).await;
        let error = |r: &Value| find(&all, &r["id"]).unwrap()["error"].clone();
        (
            error(&refs[0]),
            error(&refs[1]),
            error(&refs[2]),
            error(&refs[3]),
            idle["queries"][0]["value"]["error"].clone(),
            idle["queries"][1]["value"]["error"].clone(),
        )
    }
    let failed = |message: &str| json!({"tag":"TaskFailed","message":message});
    let remote = |message: &str, id: u64| json!({"tag":"Rejected","message":message,"data":{"_tag":"Rejected","message":message,"id":id}});
    let quota = json!({"tag":"Quota","message":"over","data":{"_tag":"Quota","message":"over"}});

    let (reject, domain, quota_error, overridden, detail, typed) =
        outcomes(&build(|app| app)).await;
    assert_eq!(reject, failed("remote rejected"), "no data on fallback");
    assert_eq!(domain, failed("refused"));
    assert_eq!(quota_error, failed("over"));
    assert_eq!(
        overridden,
        remote("refused", 8),
        "per-operation errors apply without a default"
    );
    assert_eq!(detail, failed("network unavailable"));
    assert_eq!(
        typed,
        remote("gone", 9),
        "fetches use their own declared errors"
    );

    let (reject, domain, quota_error, overridden, detail, typed) =
        outcomes(&build(|app| app.errors::<Error>())).await;
    assert_eq!(
        reject,
        json!({"tag":"Rejected","message":"remote rejected"})
    );
    assert_eq!(
        domain,
        remote("refused", 7),
        "the generic Error default accepts any tag"
    );
    assert_eq!(quota_error, quota);
    assert_eq!(overridden, remote("refused", 8));
    assert_eq!(
        detail,
        json!({"tag":"Offline","message":"network unavailable"})
    );
    assert_eq!(typed, remote("gone", 9));

    let (reject, domain, quota_error, overridden, detail, typed) =
        outcomes(&build(|app| app.errors::<QuotaError>())).await;
    assert_eq!(reject, failed("remote rejected"));
    assert_eq!(
        domain,
        failed("refused"),
        "errors outside the app default fall back"
    );
    assert_eq!(quota_error, quota, "the declared app default is preserved");
    assert_eq!(
        overridden,
        remote("refused", 8),
        "per-operation errors override the default"
    );
    assert_eq!(detail, failed("network unavailable"));
    assert_eq!(
        typed,
        remote("gone", 9),
        "per-query errors override the app default"
    );
}

#[tokio::test]
async fn history_keeps_pending_latest_roots_and_the_last_hundred_settlements() {
    let (gate_tx, mut gates) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
    let hold_gates = gate_tx.clone();
    let app = App::new("history", ())
        .command::<Gate, TaskRef>("ping", "Ping", move |_, input, tasks| {
            let gates = gate_tx.clone();
            Ok(tasks.spawn(async move {
                if input.gated {
                    let (release, released) = oneshot::channel();
                    gates.send(release).expect("test receives gates");
                    released.await.expect("test releases gate");
                }
                Ok::<(), Error>(())
            }))
        })
        .command::<Empty, TaskRef>("hold", "Long pending work", move |_, _, tasks| {
            let gates = hold_gates.clone();
            Ok(tasks.spawn(async move {
                let (release, released) = oneshot::channel();
                gates.send(release).expect("test receives gates");
                released.await.expect("test releases gate");
                Ok::<(), Error>(())
            }))
        })
        .command::<Amount, TaskRef>("save", "Keyed save", |_, input, tasks| {
            Ok(tasks
                .keyed(input.amount)
                .spawn(async { Ok::<(), Error>(()) }))
        })
        .build();

    let hold = invoke(&app, "hold", json!({})).await;
    let hold_gate = next(&mut gates).await;
    let old_save = invoke(&app, "save", json!({"amount":7})).await;
    settle(&app, &old_save).await;
    let save = invoke(&app, "save", json!({"amount":7})).await;
    settle(&app, &save).await;
    assert_ne!(old_save["id"], save["id"]);

    // Issue x before y, but settle y first: eviction follows settlement order.
    let x = invoke(&app, "ping", json!({"gated":true})).await;
    let x_gate = next(&mut gates).await;
    let y = invoke(&app, "ping", json!({"gated":true})).await;
    let y_gate = next(&mut gates).await;
    y_gate.send(()).unwrap();
    settle(&app, &y).await;
    x_gate.send(()).unwrap();
    settle(&app, &x).await;
    let mut recent = Vec::new();
    for _ in 0..99 {
        let ping = invoke(&app, "ping", json!({"gated":false})).await;
        settle(&app, &ping).await;
        recent.push(ping);
    }

    let all = tasks(&app).await;
    let ids: BTreeSet<_> = all
        .iter()
        .map(|task| task["id"].as_u64().unwrap())
        .collect();
    let mut expected: BTreeSet<_> = recent.iter().map(|t| t["id"].as_u64().unwrap()).collect();
    expected.extend([&hold, &save, &x].map(|t| t["id"].as_u64().unwrap()));
    assert_eq!(
        ids, expected,
        "pending ∪ latest root per command/key ∪ last 100 settled"
    );
    assert_eq!(all.len(), 102);
    assert!(
        find(&all, &y["id"]).is_none(),
        "y settled before x and is evicted"
    );
    assert!(find(&all, &old_save["id"]).is_none());
    assert_eq!(find(&all, &hold["id"]).unwrap()["status"], "pending");
    assert_eq!(find(&all, &save["id"]).unwrap()["status"], "done");
    assert_eq!(
        app.task("save", 7).value.unwrap().id,
        save["id"].as_u64().unwrap(),
        "the latest root for a key survives eviction"
    );
    let latest = app
        .call("app.query", json!({"name":"tasks"}))
        .await
        .unwrap()["value"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_u64().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        latest,
        [&hold, &save, recent.last().unwrap()]
            .map(|t| t["id"].as_u64().unwrap())
            .into_iter()
            .collect::<BTreeSet<_>>()
    );

    hold_gate.send(()).unwrap();
    app.call("app.idle", json!({})).await.unwrap();
}

/// Reports when aborted work is dropped.
struct Dropped(mpsc::UnboundedSender<&'static str>, &'static str);
impl Drop for Dropped {
    fn drop(&mut self) {
        let _ = self.0.send(self.1);
    }
}

#[derive(Clone, Default)]
struct Board {
    labels: Vec<String>,
}

#[tokio::test]
async fn shutdown_fails_pending_tasks_in_reverse_issue_order_and_aborts_their_work() {
    let (start_tx, mut started) = mpsc::unbounded_channel();
    let (drop_tx, mut dropped) = mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let mut builder = App::new("shutdown", Board::default())
        .errors::<Error>()
        .query::<Empty, Vec<String>>("labels", "Visible labels", |board, _| board.labels.clone())
        .command::<Empty, ()>("noop", "No-op", |_, _, _| Ok(()))
        .async_query::<Empty, u64, Error>("remote", "Remote", |_, _| Fetch::new(async { Ok(1) }));
    for name in ["first", "second", "third"] {
        let started = start_tx.clone();
        let dropped = drop_tx.clone();
        let release = release.clone();
        builder = builder.command::<Empty, TaskRef>(name, name, move |_, _, tasks| {
            tasks.optimistic(move |board: &mut Board| board.labels.push(name.into()));
            let started = started.clone();
            let dropped = dropped.clone();
            let release = release.clone();
            Ok(tasks.spawn_with(move |app| async move {
                let _guard = Dropped(dropped, name);
                started.send(name).expect("test receives starts");
                release.notified().await;
                app.commit(move |board| board.labels.push(format!("late {name}")))
                    .await;
                Ok::<(), Error>(())
            }))
        });
    }
    let app = builder.build();
    let mut refs = Vec::new();
    for name in ["first", "second", "third"] {
        refs.push(invoke(&app, name, json!({})).await);
    }
    let mut running = BTreeSet::new();
    for _ in 0..3 {
        running.insert(next(&mut started).await);
    }
    assert_eq!(running.len(), 3);
    assert_eq!(
        app.call("app.query", json!({"name":"labels"}))
            .await
            .unwrap()["value"],
        json!(["first", "second", "third"])
    );

    app.shutdown();
    let all = tasks(&app).await;
    for task in &refs {
        let task = find(&all, &task["id"]).unwrap();
        assert_eq!(task["status"], "failed");
        assert_eq!(task["error"]["tag"], "TaskFailed");
        assert!(task["error"].get("data").is_none());
    }
    assert_eq!(
        app.call("app.query", json!({"name":"labels"}))
            .await
            .unwrap()["value"],
        json!([]),
        "shutdown drops every pending overlay"
    );
    let settlements = |logs: &Value| {
        logs.as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["method"] == "app.task")
            .map(|entry| entry["name"].clone())
            .collect::<Vec<_>>()
    };
    let logs = app.call("app.logs", json!({})).await.unwrap();
    assert_eq!(
        settlements(&logs),
        [json!("third"), json!("second"), json!("first")]
    );
    let revision = app.snapshot().await.unwrap()["revision"].clone();

    app.shutdown();
    assert_eq!(tasks(&app).await, all, "shutdown is idempotent");
    assert_eq!(
        settlements(&app.call("app.logs", json!({})).await.unwrap()),
        settlements(&logs)
    );

    let mut aborted = BTreeSet::new();
    for _ in 0..3 {
        aborted.insert(next(&mut dropped).await);
    }
    assert_eq!(aborted, running, "pending work is aborted");
    release.notify_waiters();
    assert_eq!(
        app.snapshot().await.unwrap()["revision"],
        revision,
        "aborted work cannot commit late"
    );
    assert_eq!(
        app.call("app.query", json!({"name":"labels"}))
            .await
            .unwrap()["value"],
        json!([])
    );
    assert_eq!(
        app.call("app.query", json!({"name":"tasks"}))
            .await
            .unwrap()["value"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "task outcomes remain readable"
    );
    for (method, params) in [
        ("app.invoke", json!({"name":"noop"})),
        ("app.invoke", json!({"name":"first"})),
        ("app.query", json!({"name":"remote"})),
    ] {
        assert_eq!(
            app.call(method, params).await.unwrap_err().tag,
            "InstanceDisconnected"
        );
    }
}
