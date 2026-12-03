//! Lossless committed-frame coverage for multi-source optimistic publication.
use app_control::Control;
use inbox::Inbox;
use serde_json::{json, Value};

const TIMEOUT_MS: u64 = 5_000;

async fn invoke(app: &Control<Inbox>, name: &str, input: Value) -> Value {
    app.call("app.invoke", json!({"name":name,"input":input}))
        .await
        .unwrap()["result"]
        .clone()
}

async fn query(app: &Control<Inbox>, name: &str, input: Value) -> Value {
    app.call("app.query", json!({"name":name,"input":input}))
        .await
        .unwrap()["value"]
        .clone()
}

async fn tasks(app: &Control<Inbox>) -> Vec<Value> {
    app.call("app.tasks", json!({})).await.unwrap()["value"]
        .as_array()
        .unwrap()
        .clone()
}

async fn settled(app: &Control<Inbox>, reference: &Value) -> Value {
    let task = app
        .task_observer()
        .wait(reference["id"].as_u64().expect("positive task ID"))
        .await
        .unwrap();
    assert!(matches!(task.status.as_str(), "done" | "failed"));
    tasks(app)
        .await
        .into_iter()
        .find(|task| task["id"] == reference["id"])
        .expect("retained task")
}

async fn release(app: &Control<Inbox>, channel: &str, key: &str, call: u64, ok: bool) {
    assert_eq!(
        invoke(
            app,
            "probeRelease",
            json!({
                "channel":channel,"key":key,"call":call,"ok":ok
            })
        )
        .await,
        Value::Null
    );
}

async fn fetches(app: &Control<Inbox>, count: usize) -> Vec<Value> {
    let mut latest: Vec<_> = tasks(app)
        .await
        .into_iter()
        .rev()
        .filter(|task| task["name"] == "probeServer.fetch")
        .take(count)
        .collect();
    latest.reverse();
    assert_eq!(latest.len(), count);
    latest
}

async fn prime(app: &Control<Inbox>, key: &str) {
    assert_eq!(
        query(app, "probeView", json!({"key":key})).await,
        json!({"_tag":"Loading","stale":false})
    );
    let fetch = fetches(app, 1).await.remove(0);
    release(app, "fetch", key, 1, true).await;
    assert_eq!(settled(app, &fetch).await["status"], "done");
    assert_eq!(
        query(app, "probeView", json!({"key":key})).await,
        json!({"_tag":"Success","stale":false,"value":{"key":key,"values":[]}})
    );
}

async fn pair(app: &Control<Inbox>, key: &str, other_key: &str, value: &str) -> Value {
    let reference = invoke(
        app,
        "probeSavePair",
        json!({
            "key":key,"otherKey":other_key,"value":value
        }),
    )
    .await;
    assert_eq!(reference["name"], "probeSavePair");
    assert!(reference["id"].as_u64().unwrap() > 0);
    reference
}

async fn attempts(app: &Control<Inbox>, count: usize) -> Value {
    let state = app.call("app.wait", json!({
        "query":"probeState","timeoutMs":TIMEOUT_MS,
        "predicate":{"pointer":format!("/attempts/{}", count - 1),"op":"exists","value":true}
    })).await.unwrap()["value"].clone();
    assert_eq!(state["attempts"].as_array().unwrap().len(), count);
    state
}

async fn batch(
    app: &Control<Inbox>,
    releases: Value,
    targets: &[Value],
    keys: &[&str],
) -> Vec<Value> {
    let ids: Vec<_> = targets.iter().map(|task| task["id"].clone()).collect();
    let reference = invoke(
        app,
        "probeReleaseBatch",
        json!({
            "releases":releases,"taskIds":ids,"keys":keys
        }),
    )
    .await;
    assert_eq!(reference["name"], "probeReleaseBatch");
    let task = settled(app, &reference).await;
    assert_eq!(task["status"], "done");
    let frames = task["result"]
        .as_array()
        .expect("serialized batch snapshots")
        .clone();
    assert!(!frames.is_empty());
    let mut previous = 0;
    for frame in &frames {
        let revision = frame["revision"].as_u64().unwrap();
        assert!(revision >= previous);
        previous = revision;
        let queries = frame["queries"].as_array().unwrap();
        assert_eq!(queries.len(), keys.len());
        for (entry, key) in queries.iter().zip(keys) {
            assert_eq!(entry["name"], "probeView");
            assert_eq!(entry["input"], json!({"key":key}));
        }
    }
    frames
}

fn fetch_release(key: &str, call: u64) -> Value {
    json!({"channel":"fetch","key":key,"call":call,"ok":true})
}

fn view(frame: &Value, index: usize) -> &Value {
    &frame["queries"][index]["value"]
}

fn assert_values(frame: &Value, index: usize, expected: Value) {
    assert_eq!(
        view(frame, index)["value"]["values"],
        expected,
        "frame: {frame}"
    );
}

fn assert_loading(frame: &Value, index: usize) {
    assert_eq!(view(frame, index)["_tag"], "Loading", "frame: {frame}");
    assert_eq!(view(frame, index)["stale"], true);
}

#[tokio::test]
async fn append_pair_holds_both_children_until_one_atomic_publication() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    prime(&app, "a").await;
    prime(&app, "b").await;
    let save = pair(&app, "a", "b", "x").await;
    let state = attempts(&app, 1).await;
    assert_eq!(state["values"], json!({"a":["x"],"b":["x"]}));
    assert_eq!(state["attempts"][0]["key"], "a");
    assert_eq!(state["attempts"][0]["value"], "x");
    assert!(state["attempts"][0]["idempotencyKey"].as_str().is_some());
    release(&app, "save", "a", 1, true).await;
    assert_eq!(settled(&app, &save).await["status"], "done");
    let children = fetches(&app, 2).await;
    let first = batch(
        &app,
        json!([fetch_release("a", 2)]),
        &children[..1],
        &["a", "b"],
    )
    .await;
    assert!(
        first.len() > 1,
        "terminal fetch publication must be captured"
    );
    for frame in &first {
        for index in 0..2 {
            assert_loading(frame, index);
            assert_values(frame, index, json!(["x"]));
        }
    }
    assert_eq!(settled(&app, &children[0]).await["status"], "done");
    assert_eq!(
        tasks(&app)
            .await
            .into_iter()
            .find(|task| task["id"] == children[1]["id"])
            .unwrap()["status"],
        "pending"
    );
    let last = batch(&app, json!([fetch_release("b", 2)]), &children, &["a", "b"]).await;
    for frame in &last {
        assert_eq!(
            view(frame, 0)["_tag"],
            view(frame, 1)["_tag"],
            "mixed frame: {frame}"
        );
        for index in 0..2 {
            assert_values(frame, index, json!(["x"]));
        }
    }
    for index in 0..2 {
        assert_eq!(view(last.last().unwrap(), index)["_tag"], "Success");
    }
    assert_eq!(
        query(&app, "probeState", json!({})).await["values"],
        json!({})
    );
    app.shutdown();
}

#[tokio::test]
async fn shared_source_joins_pair_and_independent_save_owners() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    prime(&app, "a").await;
    prime(&app, "b").await;
    let pair_save = pair(&app, "a", "b", "p").await;
    attempts(&app, 1).await;
    release(&app, "save", "a", 1, true).await;
    assert_eq!(settled(&app, &pair_save).await["status"], "done");
    let pair_children = fetches(&app, 2).await;
    let independent = invoke(
        &app,
        "probeSave",
        json!({"key":"b","value":"q","refetch":true}),
    )
    .await;
    attempts(&app, 2).await;
    release(&app, "save", "b", 1, true).await;
    assert_eq!(settled(&app, &independent).await["status"], "done");
    let latest = fetches(&app, 1).await;
    // Settle the superseded B child too; it cannot publish or break owner links.
    let first = batch(
        &app,
        json!([fetch_release("b", 2), fetch_release("b", 3)]),
        &[pair_children[1].clone(), latest[0].clone()],
        &["b", "a"],
    )
    .await;
    for frame in &first {
        assert_loading(frame, 0);
        assert_loading(frame, 1);
        assert_values(frame, 0, json!(["p", "q"]));
        assert_values(frame, 1, json!(["p"]));
    }
    let last = batch(
        &app,
        json!([fetch_release("a", 2)]),
        &pair_children[..1],
        &["b", "a"],
    )
    .await;
    for frame in &last {
        assert_values(frame, 0, json!(["p", "q"]));
        assert_values(frame, 1, json!(["p"]));
        assert_eq!(view(frame, 0)["_tag"], view(frame, 1)["_tag"]);
    }
    for index in 0..2 {
        assert_eq!(view(last.last().unwrap(), index)["_tag"], "Success");
    }
    assert_eq!(
        query(&app, "probeState", json!({})).await["values"],
        json!({})
    );
    app.shutdown();
}

#[tokio::test]
async fn same_tick_unrelated_settlement_never_exposes_duplicate_append() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    prime(&app, "r").await;
    let save = invoke(
        &app,
        "probeSave",
        json!({"key":"r","value":"x","refetch":true}),
    )
    .await;
    attempts(&app, 1).await;
    release(&app, "save", "r", 1, true).await;
    assert_eq!(settled(&app, &save).await["status"], "done");
    let refresh = fetches(&app, 1).await.remove(0);
    assert_eq!(
        query(&app, "probeView", json!({"key":"u"})).await,
        json!({"_tag":"Loading","stale":false})
    );
    let unrelated = fetches(&app, 1).await.remove(0);
    let frames = batch(
        &app,
        json!([fetch_release("r", 2), fetch_release("u", 1)]),
        &[refresh, unrelated],
        &["r", "u"],
    )
    .await;
    assert!(
        frames.len() >= 3,
        "initial and both terminal publications must be retained"
    );
    for frame in &frames {
        assert_values(frame, 0, json!(["x"]));
    }
    let last = frames.last().unwrap();
    assert_eq!(view(last, 0)["_tag"], "Success");
    assert_eq!(
        view(last, 1),
        &json!({"_tag":"Success","stale":false,"value":{"key":"u","values":[]}})
    );
    assert_eq!(
        query(&app, "probeState", json!({})).await["values"],
        json!({})
    );
    app.shutdown();
}

#[tokio::test]
async fn equal_key_pair_appends_twice_and_shares_numbered_save_channel() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    prime(&app, "same").await;
    let rejected = pair(&app, "same", "same", "no").await;
    assert_eq!(
        attempts(&app, 1).await["values"],
        json!({"same":["no","no"]})
    );
    release(&app, "save", "same", 1, false).await;
    let failed = settled(&app, &rejected).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(
        failed["error"],
        json!({"tag":"RemoteRejected","message":"Probe save rejected for same",
        "data":{"_tag":"RemoteRejected","message":"Probe save rejected for same","id":"same"}})
    );
    assert_eq!(
        tasks(&app)
            .await
            .iter()
            .filter(|task| task["name"] == "probeServer.fetch")
            .count(),
        1
    );
    let ordinary = invoke(
        &app,
        "probeSave",
        json!({"key":"same","value":"also-no","refetch":true}),
    )
    .await;
    attempts(&app, 2).await;
    release(&app, "save", "same", 2, false).await;
    assert_eq!(settled(&app, &ordinary).await["status"], "failed");
    let accepted = pair(&app, "same", "same", "yes").await;
    assert_eq!(
        attempts(&app, 3).await["values"],
        json!({"same":["yes","yes"]})
    );
    release(&app, "save", "same", 3, true).await;
    assert_eq!(settled(&app, &accepted).await["status"], "done");
    let children = fetches(&app, 2).await;
    let frames = batch(
        &app,
        json!([fetch_release("same", 2), fetch_release("same", 3)]),
        &children,
        &["same"],
    )
    .await;
    for frame in &frames {
        assert_values(frame, 0, json!(["yes", "yes"]));
    }
    assert_eq!(view(frames.last().unwrap(), 0)["_tag"], "Success");
    // All targets already terminal: no new revision is needed to finish.
    let completed = batch(&app, json!([]), &children, &["same"]).await;
    assert_eq!(completed.len(), 1);
    assert_values(&completed[0], 0, json!(["yes", "yes"]));
    app.shutdown();
}

#[tokio::test]
async fn pair_and_batch_validate_exact_objects_and_positive_numbers() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    let invalid_inputs = [
        (
            "probeSavePair",
            json!({"key":"a","otherKey":"b","value":"x","extra":true}),
        ),
        ("probeSavePair", json!({"key":"a","value":"x"})),
        (
            "probeReleaseBatch",
            json!({"releases":[],"taskIds":[],"keys":[],"extra":true}),
        ),
        (
            "probeReleaseBatch",
            json!({"releases":[{"channel":"save","key":"a","call":1,"ok":true,"extra":true}],"taskIds":[],"keys":[]}),
        ),
        (
            "probeReleaseBatch",
            json!({"releases":[{"channel":"invalid","key":"a","call":1,"ok":true}],"taskIds":[],"keys":[]}),
        ),
    ];
    for (name, input) in invalid_inputs {
        assert!(app
            .call("app.invoke", json!({"name":name,"input":input}))
            .await
            .is_err());
    }
    for invalid in [json!(0), json!(-1), json!(1.5)] {
        assert!(app
            .call(
                "app.invoke",
                json!({"name":"probeReleaseBatch","input":{
                    "releases":[],"taskIds":[invalid],"keys":[]
                }})
            )
            .await
            .is_err());
        assert!(app.call("app.invoke", json!({"name":"probeReleaseBatch","input":{
            "releases":[{"channel":"fetch","key":"a","call":invalid,"ok":true}],"taskIds":[],"keys":[]
        }})).await.is_err());
    }
    assert!(tasks(&app).await.is_empty());
    assert_eq!(
        query(&app, "probeState", json!({})).await,
        json!({"values":{},"attempts":[]})
    );
    let frames = batch(&app, json!([]), &[], &["never-activated"]).await;
    assert_eq!(frames.len(), 1);
    assert_eq!(
        tasks(&app)
            .await
            .iter()
            .filter(|task| task["name"] == "probeServer.fetch")
            .count(),
        0
    );
    app.shutdown();
}
