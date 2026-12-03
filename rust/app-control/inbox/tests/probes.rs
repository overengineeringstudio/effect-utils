//! Portable Inbox conformance probes, exercised only through the raw control wire.
use app_control::Control;
use inbox::Inbox;
use serde_json::{json, Value};
const TIMEOUT_MS: u64 = 5_000;

async fn invoke<S: Send + 'static>(app: &Control<S>, name: &str, input: Value) -> Value {
    app.call("app.invoke", json!({"name":name,"input":input}))
        .await
        .unwrap()["result"]
        .clone()
}

async fn query<S: Send + 'static>(app: &Control<S>, name: &str, input: Value) -> Value {
    app.call("app.query", json!({"name":name,"input":input}))
        .await
        .unwrap()["value"]
        .clone()
}

async fn tasks<S: Send + 'static>(app: &Control<S>) -> Vec<Value> {
    app.call("app.tasks", json!({})).await.unwrap()["value"]
        .as_array()
        .unwrap()
        .clone()
}

fn task<'a>(all: &'a [Value], reference: &Value) -> &'a Value {
    all.iter()
        .find(|task| task["id"] == reference["id"])
        .expect("task remains in this small test's history")
}

async fn settled<S: Send + 'static>(app: &Control<S>, reference: &Value) -> Value {
    let outcome = app
        .call(
            "app.wait",
            json!({
                "query":"probeTaskOutcome","input":{"taskId":reference["id"]},
                "predicate":{"pointer":"/_tag","op":"equals","value":"Success"},
                "timeoutMs":TIMEOUT_MS
            }),
        )
        .await
        .unwrap()["value"]
        .clone();
    let current = task(&tasks(app).await, reference).clone();
    assert!(matches!(
        current["status"].as_str(),
        Some("done" | "failed")
    ));
    assert_eq!(
        outcome,
        json!({"_tag":"Success","stale":false,
        "value":{"status":current["status"]}})
    );
    current
}

async fn idle<S: Send + 'static>(app: &Control<S>) {
    app.call("app.idle", json!({"timeoutMs":TIMEOUT_MS}))
        .await
        .unwrap();
}

async fn state<S: Send + 'static>(app: &Control<S>) -> Value {
    query(app, "probeState", json!({})).await
}

async fn attempts<S: Send + 'static>(app: &Control<S>, count: usize) -> Value {
    let progress = app.call(
        "app.wait",
        json!({
            "query":"probeState","timeoutMs":TIMEOUT_MS,
            "predicate":{"pointer":format!("/attempts/{}", count - 1),"op":"exists","value":true}
        }),
    )
    .await
    .unwrap()["value"]
        .clone();
    assert_eq!(progress["attempts"].as_array().unwrap().len(), count);
    progress
}

async fn save<S: Send + 'static>(app: &Control<S>, key: &str, value: &str, refetch: bool) -> Value {
    let reference = invoke(
        app,
        "probeSave",
        json!({"key":key,"value":value,"refetch":refetch}),
    )
    .await;
    assert!(reference["id"].as_u64().unwrap() > 0);
    assert_eq!(reference["name"], "probeSave");
    reference
}

async fn release<S: Send + 'static>(
    app: &Control<S>,
    channel: &str,
    key: &str,
    call: u64,
    ok: bool,
) {
    assert_eq!(
        invoke(
            app,
            "probeRelease",
            json!({"channel":channel,"key":key,"call":call,"ok":ok})
        )
        .await,
        Value::Null
    );
}

fn rejected(kind: &str, key: &str) -> Value {
    let message = format!("Probe {kind} rejected for {key}");
    json!({"tag":"RemoteRejected","message":message,
        "data":{"_tag":"RemoteRejected","message":message,"id":key}})
}

fn uuid(value: &Value) -> &str {
    let value = value.as_str().expect("UUID string");
    assert_eq!(value.len(), 36);
    for (index, byte) in value.bytes().enumerate() {
        if [8, 13, 18, 23].contains(&index) {
            assert_eq!(byte, b'-');
        } else {
            assert!(byte.is_ascii_hexdigit());
        }
    }
    value
}

async fn wait_view<S: Send + 'static>(app: &Control<S>, key: &str, tag: &str) -> Value {
    app.call(
        "app.wait",
        json!({"query":"probeView","input":{"key":key},"timeoutMs":TIMEOUT_MS,
        "predicate":{"pointer":"/_tag","op":"equals","value":tag}}),
    )
    .await
    .unwrap()["value"]
        .clone()
}

async fn activate<S: Send + 'static>(app: &Control<S>, key: &str) {
    assert_eq!(
        query(app, "probeView", json!({"key":key})).await,
        json!({"_tag":"Loading","stale":false})
    );
    // Repeated activation is single-flight, even through the source query.
    query(app, "probeView", json!({"key":key})).await;
    query(app, "probeServer", json!({"key":key})).await;
    let all = tasks(app).await;
    assert_eq!(
        all.iter()
            .filter(|task| task["name"] == "probeServer.fetch")
            .count(),
        1
    );
    release(app, "fetch", key, 1, true).await;
    assert_eq!(
        wait_view(app, key, "Success").await,
        json!({"_tag":"Success","stale":false,"value":{"key":key,"values":[]}})
    );
}

async fn newest_fetch<S: Send + 'static>(app: &Control<S>) -> Value {
    tasks(app)
        .await
        .into_iter()
        .rev()
        .find(|task| task["name"] == "probeServer.fetch")
        .expect("save registered its child fetch")
}

#[tokio::test]
async fn failure_probes_preserve_exact_fallback_errors_without_data() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    for (mode, message) in [
        ("undeclared", "Probe undeclared failure"),
        ("invalid-data", "Probe invalid data"),
    ] {
        let expected = json!({"tag":"TaskFailed","message":message});
        let reference = invoke(&app, "probeTaskFailure", json!({"mode":mode})).await;
        assert_eq!(reference["name"], "probeTaskFailure");
        assert!(reference["id"].as_u64().unwrap() > 0);
        let outcome = settled(&app, &reference).await;
        assert_eq!(outcome["status"], "failed");
        assert_eq!(outcome["error"], expected);
        assert!(outcome["error"].get("data").is_none());

        let before = tasks(&app).await;
        query(&app, "probeQueryFailure", json!({"mode":mode})).await;
        let result = app
            .call(
                "app.wait",
                json!({
                    "query":"probeQueryFailure","input":{"mode":mode},
                    "predicate":{"pointer":"/_tag","op":"equals","value":"Failure"}
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            result["value"],
            json!({"_tag":"Failure","stale":false,"error":expected})
        );
        let all = tasks(&app).await;
        let fetches: Vec<_> = all
            .iter()
            .filter(|task| {
                task["name"] == "probeQueryFailure.fetch"
                    && !before.iter().any(|old| old["id"] == task["id"])
            })
            .collect();
        assert_eq!(fetches.len(), 1);
        assert_eq!(fetches[0]["status"], "failed");
        assert_eq!(fetches[0]["error"], expected);
        assert!(fetches[0]["error"].get("data").is_none());
    }
    idle(&app).await;
    assert_eq!(state(&app).await, json!({"values":{},"attempts":[]}));
    app.shutdown();
}

#[tokio::test]
async fn accumulating_overlays_survive_progress_and_commit_then_drop_only_failed_successor() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    assert_eq!(state(&app).await, json!({"values":{},"attempts":[]}));
    let first = save(&app, "stack-ok", "a", false).await;
    attempts(&app, 1).await;
    let second = save(&app, "stack-ok", "b", false).await;
    let pending = state(&app).await;
    assert_eq!(pending["values"], json!({"stack-ok":["a","b"]}));
    assert_eq!(pending["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(pending["attempts"][0]["key"], "stack-ok");
    assert_eq!(pending["attempts"][0]["value"], "a");
    let all = tasks(&app).await;
    assert_eq!(task(&all, &first)["status"], "pending");
    assert_eq!(task(&all, &second)["status"], "pending");
    release(&app, "save", "stack-ok", 1, true).await;
    let started = attempts(&app, 2).await;
    assert_eq!(settled(&app, &first).await["status"], "done");
    assert_eq!(started["values"], json!({"stack-ok":["a","b"]}));
    assert_eq!(task(&tasks(&app).await, &second)["status"], "pending");
    release(&app, "save", "stack-ok", 2, false).await;
    let failed = settled(&app, &second).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"], rejected("save", "stack-ok"));
    idle(&app).await;
    assert_eq!(state(&app).await["values"], json!({"stack-ok":["a"]}));
    assert_eq!(state(&app).await["attempts"].as_array().unwrap().len(), 2);
    app.shutdown();
}

#[tokio::test]
async fn failed_predecessor_rebases_later_pending_overlay_and_other_keys_are_independent() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    let first = save(&app, "stack-fail", "x", false).await;
    attempts(&app, 1).await;
    let second = save(&app, "stack-fail", "y", false).await;
    let other = save(&app, "stack-other", "z", false).await;
    let concurrent = attempts(&app, 2).await;
    assert_eq!(
        concurrent["values"],
        json!({"stack-fail":["x","y"],"stack-other":["z"]})
    );
    assert_eq!(concurrent["attempts"][1]["key"], "stack-other");
    release(&app, "save", "stack-fail", 1, false).await;
    let rebased = attempts(&app, 3).await;
    let failed = settled(&app, &first).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"], rejected("save", "stack-fail"));
    assert_eq!(
        rebased["values"],
        json!({"stack-fail":["y"],"stack-other":["z"]})
    );
    let all = tasks(&app).await;
    assert_eq!(task(&all, &second)["status"], "pending");
    assert_eq!(task(&all, &other)["status"], "pending");
    release(&app, "save", "stack-fail", 2, true).await;
    release(&app, "save", "stack-other", 1, true).await;
    idle(&app).await;
    assert_eq!(settled(&app, &second).await["status"], "done");
    assert_eq!(settled(&app, &other).await["status"], "done");
    assert_eq!(
        state(&app).await["values"],
        json!({"stack-fail":["y"],"stack-other":["z"]})
    );
    app.shutdown();
}

#[tokio::test]
async fn pending_join_and_retry_idempotency_follow_input_and_terminal_outcome() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    let first = save(&app, "uuid", "p", false).await;
    let initial = attempts(&app, 1).await;
    let first_uuid = uuid(&initial["attempts"][0]["idempotencyKey"]).to_owned();
    assert_eq!(save(&app, "uuid", "p", false).await, first);
    assert_eq!(tasks(&app).await.len(), 1);
    assert_eq!(state(&app).await["values"], json!({"uuid":["p"]}));
    assert_eq!(state(&app).await["attempts"].as_array().unwrap().len(), 1);
    release(&app, "save", "uuid", 1, false).await;
    assert_eq!(settled(&app, &first).await["status"], "failed");
    assert_eq!(state(&app).await["values"], json!({}));
    let retry = save(&app, "uuid", "p", false).await;
    assert_ne!(retry["id"], first["id"]);
    let retried = attempts(&app, 2).await;
    assert_eq!(uuid(&retried["attempts"][1]["idempotencyKey"]), first_uuid);
    release(&app, "save", "uuid", 2, false).await;
    assert_eq!(settled(&app, &retry).await["status"], "failed");
    assert_eq!(state(&app).await["values"], json!({}));
    let changed = save(&app, "uuid", "q", false).await;
    let different = attempts(&app, 3).await;
    let changed_uuid = uuid(&different["attempts"][2]["idempotencyKey"]).to_owned();
    assert_ne!(changed_uuid, first_uuid);
    release(&app, "save", "uuid", 3, true).await;
    assert_eq!(settled(&app, &changed).await["status"], "done");
    let after_success = save(&app, "uuid", "q", false).await;
    assert_ne!(after_success["id"], changed["id"]);
    let succeeded = attempts(&app, 4).await;
    let success_uuid = uuid(&succeeded["attempts"][3]["idempotencyKey"]);
    assert_ne!(success_uuid, changed_uuid);
    assert_ne!(success_uuid, first_uuid);
    release(&app, "save", "uuid", 4, true).await;
    assert_eq!(settled(&app, &after_success).await["status"], "done");
    idle(&app).await;
    assert_eq!(state(&app).await["values"], json!({"uuid":["q","q"]}));
    assert_eq!(state(&app).await["attempts"].as_array().unwrap().len(), 4);
    app.shutdown();
}

#[tokio::test]
async fn latest_refetch_inherits_both_ownership_barriers_and_obsolete_results_release_neither() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    activate(&app, "supersede").await;
    let first = save(&app, "supersede", "m", true).await;
    attempts(&app, 1).await;
    let second = save(&app, "supersede", "n", true).await;
    assert_eq!(state(&app).await["values"], json!({"supersede":["m","n"]}));
    release(&app, "save", "supersede", 1, true).await;
    attempts(&app, 2).await;
    assert_eq!(settled(&app, &first).await["status"], "done");
    let first_fetch = newest_fetch(&app).await;
    assert_eq!(first_fetch["status"], "pending");
    assert_eq!(
        tasks(&app)
            .await
            .iter()
            .filter(|task| task["name"] == "probeServer.fetch" && task["status"] == "pending")
            .count(),
        1
    );
    let loading = json!({"_tag":"Loading","stale":true,
        "value":{"key":"supersede","values":["m","n"]}});
    assert_eq!(
        query(&app, "probeView", json!({"key":"supersede"})).await,
        loading
    );
    release(&app, "save", "supersede", 2, true).await;
    assert_eq!(settled(&app, &second).await["status"], "done");
    let second_fetch = newest_fetch(&app).await;
    assert_ne!(first_fetch["id"], second_fetch["id"]);
    assert_eq!(second_fetch["status"], "pending");
    assert_eq!(
        query(&app, "probeView", json!({"key":"supersede"})).await,
        loading
    );
    // Activation joins the latest generation without allocating another gate call.
    assert_eq!(newest_fetch(&app).await["id"], second_fetch["id"]);
    release(&app, "fetch", "supersede", 2, true).await;
    // Cancellation and completion are both terminal; neither may publish this old snapshot.
    settled(&app, &first_fetch).await;
    assert_eq!(state(&app).await["values"], json!({"supersede":["m","n"]}));
    assert_eq!(
        query(&app, "probeServer", json!({"key":"supersede"})).await,
        json!({"_tag":"Loading","stale":true,"value":{"key":"supersede","values":[]}})
    );
    assert_eq!(
        query(&app, "probeView", json!({"key":"supersede"})).await,
        loading
    );
    assert_eq!(task(&tasks(&app).await, &second_fetch)["status"], "pending");
    release(&app, "fetch", "supersede", 3, true).await;
    let fresh =
        json!({"_tag":"Success","stale":false,"value":{"key":"supersede","values":["m","n"]}});
    assert_eq!(wait_view(&app, "supersede", "Success").await, fresh);
    assert_eq!(settled(&app, &second_fetch).await["status"], "done");
    idle(&app).await;
    let snapshot = app
        .call(
            "app.snapshot",
            json!({"queries":["probeState",
        {"name":"probeServer","input":{"key":"supersede"}},
        {"name":"probeView","input":{"key":"supersede"}}]}),
        )
        .await
        .unwrap();
    assert_eq!(snapshot["queries"][0]["value"]["values"], json!({}));
    assert_eq!(snapshot["queries"][1]["value"], fresh);
    assert_eq!(snapshot["queries"][2]["value"], fresh);
    assert_eq!(task(&tasks(&app).await, &first)["status"], "done");
    assert_eq!(task(&tasks(&app).await, &second)["status"], "done");
    app.shutdown();
}

#[tokio::test]
async fn child_fetch_failure_drops_its_overlay_without_failing_the_successful_command() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    activate(&app, "failure").await;
    let reference = save(&app, "failure", "x", true).await;
    attempts(&app, 1).await;
    release(&app, "save", "failure", 1, true).await;
    assert_eq!(settled(&app, &reference).await["status"], "done");
    let fetch = newest_fetch(&app).await;
    assert_eq!(state(&app).await["values"]["failure"], json!(["x"]));
    let other = save(&app, "held", "y", false).await;
    attempts(&app, 2).await;
    release(&app, "fetch", "failure", 2, false).await;
    let failed = settled(&app, &fetch).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"], rejected("fetch", "failure"));
    assert_eq!(
        wait_view(&app, "failure", "Failure").await,
        json!({"_tag":"Failure","stale":true,"value":{"key":"failure","values":[]},
            "error":rejected("fetch", "failure")})
    );
    assert_eq!(state(&app).await["values"], json!({"held":["y"]}));
    let all = tasks(&app).await;
    assert_eq!(task(&all, &reference)["status"], "done");
    assert!(task(&all, &reference).get("error").is_none());
    assert_eq!(task(&all, &other)["status"], "pending");
    // Shutdown explicitly aborts the deliberately held, unrelated save gate.
    app.shutdown();
}

#[tokio::test]
async fn release_before_waiter_is_numbered_and_does_not_write_state() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    let before = app
        .call("app.query", json!({"name":"probeState"}))
        .await
        .unwrap();
    // Release out of order: call identity determines the outcome.
    release(&app, "save", "queued", 2, true).await;
    release(&app, "save", "queued", 1, false).await;
    assert_eq!(
        app.call("app.query", json!({"name":"probeState"}))
            .await
            .unwrap()["value"],
        before["value"]
    );
    let first = save(&app, "queued", "x", false).await;
    assert_eq!(settled(&app, &first).await["status"], "failed");
    let second = save(&app, "queued", "y", false).await;
    assert_eq!(settled(&app, &second).await["status"], "done");
    idle(&app).await;
    assert_eq!(state(&app).await["values"], json!({"queued":["y"]}));
    assert_eq!(state(&app).await["attempts"].as_array().unwrap().len(), 2);
    app.shutdown();
}

#[tokio::test]
async fn deferred_refetch_releases_only_its_overlay_in_the_first_success_frame() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    activate(&app, "deferred").await;
    let first = save(&app, "deferred", "d", true).await;
    attempts(&app, 1).await;
    let second = save(&app, "deferred", "e", true).await;
    assert_eq!(
        query(&app, "probeView", json!({"key":"deferred"})).await,
        json!({"_tag":"Success","stale":false,"value":{"key":"deferred","values":["d","e"]}})
    );
    release(&app, "save", "deferred", 1, true).await;
    attempts(&app, 2).await;
    assert_eq!(settled(&app, &first).await["status"], "done");
    assert_eq!(
        tasks(&app)
            .await
            .iter()
            .filter(|task| task["name"] == "probeServer.fetch" && task["status"] == "pending")
            .count(),
        1
    );
    assert_eq!(
        query(&app, "probeView", json!({"key":"deferred"})).await,
        json!({"_tag":"Loading","stale":true,"value":{"key":"deferred","values":["d","e"]}})
    );
    release(&app, "fetch", "deferred", 2, true).await;
    assert_eq!(
        wait_view(&app, "deferred", "Success").await,
        json!({"_tag":"Success","stale":false,"value":{"key":"deferred","values":["d","e"]}})
    );
    assert_eq!(
        query(&app, "probeServer", json!({"key":"deferred"})).await,
        json!({"_tag":"Success","stale":false,"value":{"key":"deferred","values":["d"]}})
    );
    assert_eq!(state(&app).await["values"], json!({"deferred":["e"]}));
    assert_eq!(task(&tasks(&app).await, &second)["status"], "pending");
    release(&app, "save", "deferred", 2, true).await;
    release(&app, "fetch", "deferred", 3, true).await;
    idle(&app).await;
    assert_eq!(settled(&app, &second).await["status"], "done");
    let snapshot = app
        .call(
            "app.snapshot",
            json!({"queries":["probeState",
        {"name":"probeView","input":{"key":"deferred"}}]}),
        )
        .await
        .unwrap();
    assert_eq!(snapshot["queries"][0]["value"]["values"], json!({}));
    assert_eq!(
        snapshot["queries"][1]["value"],
        json!({"_tag":"Success","stale":false,"value":{"key":"deferred","values":["d","e"]}})
    );
    app.shutdown();
}

#[tokio::test]
async fn failed_successor_does_not_release_accepted_predecessor_pending_refetch() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    activate(&app, "accepted").await;
    let first = save(&app, "accepted", "a", true).await;
    attempts(&app, 1).await;
    let second = save(&app, "accepted", "b", true).await;
    release(&app, "save", "accepted", 1, true).await;
    attempts(&app, 2).await;
    assert_eq!(settled(&app, &first).await["status"], "done");
    let fetch = newest_fetch(&app).await;
    assert_eq!(fetch["status"], "pending");
    assert_eq!(state(&app).await["values"], json!({"accepted":["a","b"]}));
    release(&app, "save", "accepted", 2, false).await;
    let failed = settled(&app, &second).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"], rejected("save", "accepted"));
    assert_eq!(task(&tasks(&app).await, &fetch)["status"], "pending");
    assert_eq!(state(&app).await["values"], json!({"accepted":["a"]}));
    assert_eq!(
        query(&app, "probeView", json!({"key":"accepted"})).await,
        json!({"_tag":"Loading","stale":true,"value":{"key":"accepted","values":["a"]}})
    );
    release(&app, "fetch", "accepted", 2, true).await;
    assert_eq!(
        wait_view(&app, "accepted", "Success").await,
        json!({"_tag":"Success","stale":false,"value":{"key":"accepted","values":["a"]}})
    );
    idle(&app).await;
    assert_eq!(state(&app).await["values"], json!({}));
    app.shutdown();
}

#[tokio::test]
async fn describe_exposes_positive_numbered_inputs_and_no_declared_outcome_errors() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    let description = app.call("app.describe", json!({})).await.unwrap();
    let ops = description["ops"].as_array().unwrap();
    for (name, field) in [("probeTaskOutcome", "taskId"), ("probeRelease", "call")] {
        let op = ops.iter().find(|op| op["name"] == name).unwrap();
        let input = &op["input"];
        assert!(input["required"]
            .as_array()
            .unwrap()
            .contains(&json!(field)));
        let property = &input["properties"][field];
        assert_eq!(property["type"], "integer");
        assert!(
            property["minimum"]
                .as_f64()
                .is_some_and(|minimum| minimum >= 1.0)
                || property["exclusiveMinimum"]
                    .as_f64()
                    .is_some_and(|minimum| minimum >= 0.0)
        );
    }
    let outcome = ops
        .iter()
        .find(|op| op["name"] == "probeTaskOutcome")
        .unwrap();
    assert!(outcome.get("errors").is_none());
    for invalid in [json!(0), json!(-1), json!(1.5)] {
        assert!(app
            .call(
                "app.query",
                json!({
                    "name":"probeTaskOutcome","input":{"taskId":invalid}
                })
            )
            .await
            .is_err());
        assert!(app.call("app.invoke", json!({
            "name":"probeRelease","input":{"channel":"save","key":"invalid","call":invalid,"ok":true}
        })).await.is_err());
    }
    assert_eq!(state(&app).await, json!({"values":{},"attempts":[]}));
    app.shutdown();
}

#[tokio::test]
async fn explicit_latest_refetch_ignores_obsolete_success_and_failure_and_activation_joins() {
    let inbox = Inbox::default().into_app();
    let app = inbox.control();
    activate(&app, "remote").await;
    let first = save(&app, "remote", "x", true).await;
    attempts(&app, 1).await;
    release(&app, "save", "remote", 1, true).await;
    assert_eq!(settled(&app, &first).await["status"], "done");
    let first_fetch = newest_fetch(&app).await;
    let second = save(&app, "remote", "y", true).await;
    attempts(&app, 2).await;
    release(&app, "save", "remote", 2, true).await;
    assert_eq!(settled(&app, &second).await["status"], "done");
    let second_fetch = newest_fetch(&app).await;
    assert_ne!(first_fetch["id"], second_fetch["id"]);
    let latest = invoke(&app, "probeRefetchServer", json!({"key":"remote"})).await;
    assert_eq!(latest["name"], "probeServer.fetch");
    assert_ne!(latest["id"], second_fetch["id"]);
    let loading =
        json!({"_tag":"Loading","stale":true,"value":{"key":"remote","values":["x","y"]}});
    assert_eq!(
        query(&app, "probeView", json!({"key":"remote"})).await,
        loading
    );
    query(&app, "probeServer", json!({"key":"remote"})).await;
    assert_eq!(newest_fetch(&app).await["id"], latest["id"]);

    release(&app, "fetch", "remote", 2, true).await;
    assert_eq!(settled(&app, &first_fetch).await["status"], "done");
    assert_eq!(state(&app).await["values"], json!({"remote":["x","y"]}));
    assert_eq!(
        query(&app, "probeServer", json!({"key":"remote"})).await,
        json!({"_tag":"Loading","stale":true,"value":{"key":"remote","values":[]}})
    );
    assert_eq!(
        query(&app, "probeView", json!({"key":"remote"})).await,
        loading
    );

    release(&app, "fetch", "remote", 3, false).await;
    let obsolete = settled(&app, &second_fetch).await;
    assert_eq!(obsolete["status"], "failed");
    assert_eq!(obsolete["error"], rejected("fetch", "remote"));
    assert_eq!(state(&app).await["values"], json!({"remote":["x","y"]}));
    assert_eq!(
        query(&app, "probeServer", json!({"key":"remote"})).await,
        json!({"_tag":"Loading","stale":true,"value":{"key":"remote","values":[]}})
    );
    assert_eq!(
        query(&app, "probeView", json!({"key":"remote"})).await,
        loading
    );
    assert_eq!(task(&tasks(&app).await, &latest)["status"], "pending");

    release(&app, "fetch", "remote", 4, true).await;
    let fresh = json!({"_tag":"Success","stale":false,"value":{"key":"remote","values":["x","y"]}});
    assert_eq!(wait_view(&app, "remote", "Success").await, fresh);
    assert_eq!(settled(&app, &latest).await["status"], "done");
    idle(&app).await;
    let snapshot = app
        .call(
            "app.snapshot",
            json!({"queries":["probeState",
        {"name":"probeServer","input":{"key":"remote"}},
        {"name":"probeView","input":{"key":"remote"}}]}),
        )
        .await
        .unwrap();
    assert_eq!(snapshot["queries"][0]["value"]["values"], json!({}));
    assert_eq!(snapshot["queries"][1]["value"], fresh);
    assert_eq!(snapshot["queries"][2]["value"], fresh);
    app.shutdown();
}
