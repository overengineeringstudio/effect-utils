use app_control::schemars::JsonSchema;
use app_control::{App, AsyncValue, Control, Error, Fetch, QueryReceipt, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::Semaphore;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Input {
    amount: u64,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Refresh {
    amount: u64,
    overlay: u64,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PositiveInput {
    #[schemars(range(min = 1))]
    amount: u64,
}

#[derive(Clone)]
struct Source<T> {
    gate: Arc<Semaphore>,
    outcomes: Arc<Mutex<VecDeque<Result<T>>>>,
    inputs: Arc<Mutex<Vec<u64>>>,
}
impl<T: Send + 'static> Source<T> {
    fn new(outcomes: impl IntoIterator<Item = Result<T>>) -> Self {
        Self {
            gate: Arc::new(Semaphore::new(0)),
            outcomes: Arc::new(Mutex::new(outcomes.into_iter().collect())),
            inputs: Arc::new(Mutex::new(Vec::new())),
        }
    }
    fn load(&self, amount: u64) -> Fetch<T> {
        self.inputs.lock().unwrap().push(amount);
        let gate = self.gate.clone();
        let outcomes = self.outcomes.clone();
        Fetch::new(async move {
            gate.acquire().await.unwrap().forget();
            outcomes
                .lock()
                .unwrap()
                .pop_front()
                .expect("declared source outcome")
        })
    }
    fn finish(&self) {
        self.gate.add_permits(1);
    }
    fn calls(&self) -> Vec<u64> {
        self.inputs.lock().unwrap().clone()
    }
}

fn fixture(a: Source<String>, b: Source<u64>, selected: Arc<AtomicUsize>) -> Control<u64> {
    App::new("projected", 0u64)
        .query::<Empty, u64>("overlay", "Current overlay", |state, _| *state)
        .async_query::<Input, String, Error>("first", "First remote source", move |_, i| {
            a.load(i.amount)
        })
        .async_query::<Input, u64, Error>("second", "Second remote source", move |_, i| {
            b.load(i.amount)
        })
        .operation_errors::<Error>("first")
        .operation_errors::<Error>("second")
        .projected_query::<Input, (String, u64), String>(
            "rendered",
            "Render remote data with local state",
            &["first", "second"],
            move |state, input, (a, b)| {
                selected.fetch_add(1, Ordering::SeqCst);
                format!("{a}:{b}:{}:{state}", input.amount)
            },
        )
        .projected_query::<Input, (u64, String), String>(
            "reversed",
            "Reverse source declaration order",
            &["second", "first"],
            |state, input, (b, a)| format!("{a}:{b}:{}:{state}", input.amount),
        )
        .projected_query::<Input, (String, String), String>(
            "repeated",
            "Reuse one source twice",
            &["first", "first"],
            |_, _, (a, b)| format!("{a}/{b}"),
        )
        .command::<Refresh, ()>(
            "refresh",
            "Update overlay and refetch original sources",
            |state, i, tasks| {
                *state = i.overlay;
                tasks.refetch("first", json!({"amount":i.amount}));
                tasks.refetch("second", json!({"amount":i.amount}));
                Ok(())
            },
        )
        .command::<Input, ()>("setOverlay", "Update only local state", |state, i, _| {
            *state = i.amount;
            Ok(())
        })
        .command::<Empty, ()>(
            "invalidRefetch",
            "Projected queries are not fetch identities",
            |_, _, tasks| {
                tasks.refetch("rendered", json!({"amount":9}));
                Ok(())
            },
        )
        .build()
}
async fn query(app: &Control<u64>, name: &str) -> Value {
    app.call("app.query", json!({"name":name,"input":{"amount":9}}))
        .await
        .unwrap()
}
async fn wait_tag(app: &Control<u64>, name: &str, tag: &str) {
    app.call("app.wait",json!({"query":name,"input":{"amount":9},"predicate":{"pointer":"/_tag","op":"equals","value":tag}})).await.unwrap();
}
fn failure(tag: &str) -> Error {
    Error::new(tag, format!("{tag} unavailable"))
}

#[tokio::test]
async fn projections_share_sources_and_project_stale_values_at_the_command_revision() {
    let a = Source::new([Ok("server".to_owned()), Err(failure("FirstOffline"))]);
    let b = Source::new([Ok(7u64), Err(failure("SecondOffline"))]);
    let selected = Arc::new(AtomicUsize::new(0));
    let app = fixture(a.clone(), b.clone(), selected.clone());
    let initial = query(&app, "rendered").await;
    assert_eq!(
        initial,
        json!({"value":{"_tag":"Loading","stale":false},"revision":0})
    );
    for name in ["rendered", "reversed", "repeated", "first", "second"] {
        query(&app, name).await;
    }
    assert_eq!(a.calls(), vec![9]);
    assert_eq!(b.calls(), vec![9]);
    let tasks = app.call("app.tasks", json!({})).await.unwrap();
    assert_eq!(tasks["value"].as_array().unwrap().len(), 2);
    assert_eq!(tasks["value"][0]["name"], "first.fetch");
    assert_eq!(tasks["value"][1]["name"], "second.fetch");
    assert_eq!(selected.load(Ordering::SeqCst), 0);

    a.finish();
    wait_tag(&app, "first", "Success").await;
    assert_eq!(
        query(&app, "rendered").await["value"],
        json!({"_tag":"Loading","stale":false})
    );
    assert_eq!(selected.load(Ordering::SeqCst), 0);
    b.finish();
    app.call("app.idle", json!({})).await.unwrap();
    let success = query(&app, "rendered").await;
    let typed: QueryReceipt<AsyncValue<String>> = serde_json::from_value(success.clone()).unwrap();
    assert_eq!(typed.value, AsyncValue::Success("server:7:9:0".into()));
    assert_eq!(success["revision"], 2);
    assert_eq!(query(&app, "reversed").await["value"], success["value"]);
    assert_eq!(
        query(&app, "repeated").await["value"]["value"],
        "server/server"
    );
    let original = query(&app, "first").await["value"].clone();
    assert_eq!(
        original,
        json!({"_tag":"Success","stale":false,"value":"server"})
    );

    let receipt = app
        .call(
            "app.invoke",
            json!({"name":"refresh","input":{"amount":9,"overlay":5},"returnQueries":["overlay"]}),
        )
        .await
        .unwrap();
    let stale = query(&app, "rendered").await;
    assert_eq!(stale["revision"], receipt["revision"]);
    assert_eq!(
        receipt["queries"][0],
        json!({"name":"overlay","input":{},"value":5})
    );
    assert_eq!(
        stale["value"],
        json!({"_tag":"Loading","stale":true,"value":"server:7:9:5"})
    );
    assert_eq!(
        query(&app, "first").await["value"],
        json!({"_tag":"Loading","stale":true,"value":"server"})
    );
    for name in ["rendered", "reversed", "repeated"] {
        query(&app, name).await;
    }
    assert_eq!(a.calls(), vec![9, 9]);
    assert_eq!(b.calls(), vec![9, 9]);
    assert_eq!(
        app.call("app.tasks", json!({})).await.unwrap()["value"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // Failure outranks a loading source even when the failure is declared second.
    b.finish();
    wait_tag(&app, "second", "Failure").await;
    assert_eq!(
        query(&app, "rendered").await["value"],
        json!({"_tag":"Failure","stale":true,"value":"server:7:9:5","error":failure("SecondOffline")})
    );
    a.finish();
    app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(
        query(&app, "rendered").await["value"]["error"],
        json!(failure("FirstOffline"))
    );
    assert_eq!(
        query(&app, "reversed").await["value"]["error"],
        json!(failure("SecondOffline"))
    );
    let receipt = app
        .call(
            "app.invoke",
            json!({"name":"setOverlay","input":{"amount":8},"returnQueries":["overlay"]}),
        )
        .await
        .unwrap();
    let failed = query(&app, "rendered").await;
    assert_eq!(failed["revision"], receipt["revision"]);
    assert_eq!(
        failed["value"],
        json!({"_tag":"Failure","stale":true,"value":"server:7:9:8","error":failure("FirstOffline")})
    );
    assert_eq!(
        query(&app, "first").await["value"],
        json!({"_tag":"Failure","stale":true,"value":"server","error":failure("FirstOffline")})
    );
    assert_eq!(query(&app, "second").await["value"]["value"], 7);
    assert_eq!(a.calls(), vec![9, 9]);
    assert_eq!(b.calls(), vec![9, 9]);

    assert_eq!(
        app.call("app.snapshot", json!({"queries":["rendered"]}))
            .await
            .unwrap_err()
            .tag,
        "InvalidInput"
    );
    app.call("app.invoke", json!({"name":"invalidRefetch"}))
        .await
        .unwrap();
    let idle = app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(idle["tasks"][4]["error"]["tag"], "TaskFailed");
    assert_eq!(query(&app, "rendered").await["value"], failed["value"]);
    assert_eq!(a.calls(), vec![9, 9]);
    assert_eq!(b.calls(), vec![9, 9]);
}

#[tokio::test]
async fn initial_failures_win_over_loading_and_follow_declaration_order_without_selecting() {
    let a = Source::new([Err::<String, _>(failure("FirstOffline"))]);
    let b = Source::new([Err::<u64, _>(failure("SecondOffline"))]);
    let selected = Arc::new(AtomicUsize::new(0));
    let app = fixture(a.clone(), b.clone(), selected.clone());
    query(&app, "rendered").await;
    b.finish();
    wait_tag(&app, "second", "Failure").await;
    assert_eq!(
        query(&app, "rendered").await["value"],
        json!({"_tag":"Failure","stale":false,"error":failure("SecondOffline")})
    );
    a.finish();
    app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(
        query(&app, "rendered").await["value"],
        json!({"_tag":"Failure","stale":false,"error":failure("FirstOffline")})
    );
    assert_eq!(
        query(&app, "reversed").await["value"],
        json!({"_tag":"Failure","stale":false,"error":failure("SecondOffline")})
    );
    assert_eq!(selected.load(Ordering::SeqCst), 0);
    assert_eq!(a.calls(), vec![9]);
    assert_eq!(b.calls(), vec![9]);
}

#[tokio::test]
async fn one_success_cannot_turn_an_initial_failure_into_a_stale_projection() {
    let a = Source::new([Ok("server".to_owned())]);
    let b = Source::new([Err::<u64, _>(failure("SecondOffline"))]);
    let selected = Arc::new(AtomicUsize::new(0));
    let app = fixture(a.clone(), b.clone(), selected.clone());
    query(&app, "rendered").await;
    a.finish();
    b.finish();
    app.call("app.idle", json!({})).await.unwrap();
    assert_eq!(
        query(&app, "rendered").await["value"],
        json!({"_tag":"Failure","stale":false,"error":failure("SecondOffline")})
    );
    assert_eq!(selected.load(Ordering::SeqCst), 0);
    assert_eq!(
        query(&app, "first").await["value"],
        json!({"_tag":"Success","stale":false,"value":"server"})
    );
}

#[tokio::test]
async fn projection_and_all_original_source_inputs_are_validated_before_fetching() {
    let calls = Arc::new(AtomicUsize::new(0));
    let first = calls.clone();
    let second = calls.clone();
    let app = App::new("validation", 0u64)
        .async_query::<Input, u64, Error>("first", "Permissive source", move |_, i| {
            first.fetch_add(1, Ordering::SeqCst);
            Fetch::new(async move { Ok(i.amount) })
        })
        .async_query::<PositiveInput, u64, Error>("second", "Positive source", move |_, i| {
            second.fetch_add(1, Ordering::SeqCst);
            Fetch::new(async move { Ok(i.amount) })
        })
        .projected_query::<Input, (u64, u64), u64>(
            "rendered",
            "Sum sources and original input",
            &["first", "second"],
            |_, i, (a, b)| a + b + i.amount,
        )
        .build();
    for input in [
        Value::Null,
        json!({}),
        json!({"amount":"9"}),
        json!({"amount":-1}),
        json!({"amount":9,"extra":true}),
        json!({"amount":0}),
    ] {
        assert_eq!(
            app.call("app.query", json!({"name":"rendered","input":input}))
                .await
                .unwrap_err()
                .tag,
            "InvalidInput"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            app.call("app.tasks", json!({})).await.unwrap()["value"],
            json!([])
        );
        assert_eq!(app.snapshot().await.unwrap()["revision"], 0);
    }
    let initial = app
        .call("app.query", json!({"name":"rendered","input":{"amount":9}}))
        .await
        .unwrap();
    app.call("app.idle", json!({})).await.unwrap();
    let success = app
        .call("app.query", json!({"name":"rendered","input":{"amount":9}}))
        .await
        .unwrap();
    assert_eq!(success["value"]["value"], 27);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let description = app.call("app.describe", json!({})).await.unwrap();
    let op = description["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "rendered")
        .unwrap();
    let validator = jsonschema::validator_for(&op["output"]).unwrap();
    assert!(validator.is_valid(&initial));
    assert!(validator.is_valid(&success));
    assert_eq!(op["kind"], "query");
    assert_eq!(op["effect"], "read");
    let input_validator = jsonschema::validator_for(&op["input"]).unwrap();
    assert!(input_validator.is_valid(&op["examples"][0]["input"]));
}

#[test]
fn invalid_projection_declarations_are_rejected_and_forward_sources_are_supported() {
    assert!(std::panic::catch_unwind(|| {
        App::new("empty", ()).projected_query::<Empty, (), u64>(
            "rendered",
            "Empty sources",
            &[],
            |_, _, ()| 0,
        );
    })
    .is_err());
    for source in ["missing", "sync", "command", "projected"] {
        assert!(
            std::panic::catch_unwind(|| {
                App::new("invalid", ())
                    .query::<Empty, u64>("sync", "Synchronous value", |_, _| 1)
                    .command::<Empty, ()>("command", "Command", |_, _, _| Ok(()))
                    .async_query::<Empty, u64, Error>("async", "Async value", |_, _| {
                        Fetch::new(async { Ok(1) })
                    })
                    .projected_query::<Empty, (u64,), u64>(
                        "projected",
                        "Valid projection",
                        &["async"],
                        |_, _, (value,)| value,
                    )
                    .projected_query::<Empty, (u64,), u64>(
                        "invalid",
                        "Invalid source",
                        &[source],
                        |_, _, (value,)| value,
                    )
                    .build();
            })
            .is_err(),
            "accepted non-async source {source}"
        );
    }
    App::new("forward", ())
        .projected_query::<Empty, (u64,), u64>(
            "projected",
            "Forward declaration",
            &["async"],
            |_, _, (value,)| value,
        )
        .async_query::<Empty, u64, Error>("async", "Async value", |_, _| {
            Fetch::new(async { Ok(1) })
        })
        .build();
}

#[tokio::test]
async fn single_source_projection_reuses_an_original_pending_read_and_accepts_null_values() {
    let source = Source::new([Ok(None::<u64>)]);
    let loader = source.clone();
    let app = App::new("nullable", 4u64)
        .projected_query::<Empty, (Option<u64>,), u64>(
            "rendered",
            "Render a nullable source",
            &["source"],
            |state, _, (value,)| value.unwrap_or(*state),
        )
        .async_query::<Empty, Option<u64>, _>("source", "Nullable remote source", move |_, _| {
            loader.load(0)
        })
        .build();
    assert_eq!(
        app.call("app.query", json!({"name":"source"}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Loading","stale":false})
    );
    assert_eq!(
        app.call("app.query", json!({"name":"rendered"}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Loading","stale":false})
    );
    assert_eq!(source.calls(), vec![0]);
    source.finish();
    let idle = app.call("app.idle", json!({})).await.unwrap();
    let projected = app
        .call("app.query", json!({"name":"rendered"}))
        .await
        .unwrap();
    assert_eq!(
        projected,
        json!({"value":{"_tag":"Success","stale":false,"value":4},"revision":idle["revision"]})
    );
    assert_eq!(
        app.call("app.query", json!({"name":"source"}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Success","stale":false,"value":null})
    );
    assert_eq!(source.calls(), vec![0]);
    assert_eq!(idle["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(
        app.snapshot().await.unwrap()["queries"],
        json!([{"name":"tasks","input":{},"value":idle["tasks"]}])
    );
}
