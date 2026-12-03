use app_control::{App, Control, Error, Fetch, QuerySelection, TaskRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use tokio::sync::oneshot;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Input {
    amount: u64,
}

fn selected(name: &str, amount: u64) -> QuerySelection {
    QuerySelection::Input {
        name: name.into(),
        input: json!({"amount": amount}),
    }
}

fn counter() -> Control<u64> {
    App::new("observation-counter", 0u64)
        .query::<Input, u64>("scaled", "Parameterized count", |state, input| {
            *state * input.amount
        })
        .command::<Input, ()>("add", "Commit count", |state, input, _| {
            *state += input.amount;
            Ok(())
        })
        .build()
}

async fn add(app: &Control<u64>, amount: u64) {
    app.call(
        "app.invoke",
        json!({"name":"add", "input":{"amount":amount}}),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn observation_is_passive_for_async_and_projected_queries() {
    let loads = Arc::new(AtomicUsize::new(0));
    let calls = loads.clone();
    let app = App::new("passive-observation", ())
        .async_query::<Input, u64, Error>("remote", "Remote source", move |_, input| {
            calls.fetch_add(1, Ordering::SeqCst);
            Fetch::new(async move { Ok(input.amount) })
        })
        .projected_query::<Input, (u64,), u64>(
            "view",
            "Remote projection",
            &["remote"],
            |_, _, (value,)| value,
        )
        .build();
    let before = app.snapshot().await.unwrap();
    let mut observation = app
        .observe(vec![selected("view", 7), selected("remote", 9)])
        .unwrap();
    assert_eq!(
        observation.next().await.unwrap(),
        json!({"revision":0,"queries":[
            {"name":"view","input":{"amount":7},"value":{"_tag":"Loading","stale":false}},
            {"name":"remote","input":{"amount":9},"value":{"_tag":"Loading","stale":false}}
        ]})
    );
    assert_eq!(loads.load(Ordering::SeqCst), 0);
    assert_eq!(app.snapshot().await.unwrap(), before);
    assert_eq!(observation.try_next().unwrap(), None);
    drop(observation);
    assert_eq!(app.snapshot().await.unwrap(), before);
    assert_eq!(loads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn initial_and_all_committed_frames_preserve_parameter_order_without_coalescing() {
    let app = counter();
    add(&app, 2).await;
    let mut observation = app
        .observe(vec![
            selected("scaled", 3),
            selected("scaled", 2),
            selected("scaled", 3),
        ])
        .unwrap();
    // Queue many commits before reading even the initial snapshot.
    for _ in 0..128 {
        add(&app, 1).await;
    }
    add(&app, 0).await;
    for offset in 0..=129u64 {
        let count = 2 + offset.min(128);
        assert_eq!(
            observation.next().await.unwrap(),
            json!({"revision":offset+1,"queries":[
                {"name":"scaled","input":{"amount":3},"value":count*3},
                {"name":"scaled","input":{"amount":2},"value":count*2},
                {"name":"scaled","input":{"amount":3},"value":count*3}
            ]})
        );
    }
    assert_eq!(observation.try_next().unwrap(), None);
    assert_eq!(app.snapshot().await.unwrap()["revision"], 130);
}

#[tokio::test]
async fn empty_selection_still_observes_every_committed_revision() {
    let app = counter();
    let mut observation = app.observe(vec![]).unwrap();
    add(&app, 0).await;
    add(&app, 0).await;
    for revision in 0..=2 {
        assert_eq!(
            observation.try_next().unwrap(),
            Some(json!({"revision":revision,"queries":[]}))
        );
    }
    assert_eq!(observation.try_next().unwrap(), None);
}

#[tokio::test]
async fn invalid_selections_fail_without_mutation_or_subscription() {
    let app = counter();
    for selection in [
        QuerySelection::Name("missing".into()),
        QuerySelection::Name("add".into()),
        QuerySelection::Name("scaled".into()),
        QuerySelection::Input {
            name: "tasks".into(),
            input: json!({"amount":1}),
        },
    ] {
        assert!(app.observe(vec![selection]).is_err());
    }
    assert_eq!(app.snapshot().await.unwrap()["revision"], 0);
    let mut observation = app
        .observe(vec![QuerySelection::Name("tasks".into())])
        .unwrap();
    assert_eq!(
        observation.next().await.unwrap(),
        json!({"revision":0,"queries":[{"name":"tasks","input":{},"value":[]}]})
    );
}

#[tokio::test]
async fn dropping_observation_unregisters_selected_projection_work() {
    let evaluations = Arc::new(AtomicUsize::new(0));
    let calls = evaluations.clone();
    let app = App::new("drop-observation", 0u64)
        .query::<Input, u64>("selected", "Count evaluations", move |state, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            *state
        })
        .command::<Empty, ()>("tick", "Commit", |state, _, _| {
            *state += 1;
            Ok(())
        })
        .build();
    let observation = app.observe(vec![selected("selected", 1)]).unwrap();
    assert_eq!(evaluations.load(Ordering::SeqCst), 1);
    app.call("app.invoke", json!({"name":"tick"}))
        .await
        .unwrap();
    assert_eq!(evaluations.load(Ordering::SeqCst), 2);
    drop(observation);
    app.call("app.invoke", json!({"name":"tick"}))
        .await
        .unwrap();
    assert_eq!(evaluations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn observation_does_not_retain_app_and_drains_committed_frames_after_drop() {
    let state = Arc::new(());
    let lifetime = Arc::downgrade(&state);
    let app = App::new("weak-observation", state).build();
    let mut observation = app.observe(vec![]).unwrap();
    drop(app);
    assert!(lifetime.upgrade().is_none());
    assert_eq!(
        observation.next().await.unwrap(),
        json!({"revision":0,"queries":[]})
    );
    assert_eq!(
        observation.next().await.unwrap_err().tag,
        "InstanceDisconnected"
    );
    assert_eq!(
        observation.try_next().unwrap_err().tag,
        "InstanceDisconnected"
    );
    drop(observation);
}

#[tokio::test]
async fn shutdown_delivers_final_frame_then_closes_even_while_control_is_retained() {
    let app = counter();
    let mut observation = app.observe(vec![selected("scaled", 1)]).unwrap();
    add(&app, 3).await;
    app.shutdown();
    for revision in 0..=2 {
        let frame = observation.next().await.unwrap();
        assert_eq!(frame["revision"], revision);
        assert_eq!(
            frame["queries"][0]["value"],
            if revision == 0 { 0 } else { 3 }
        );
    }
    assert_eq!(
        observation.next().await.unwrap_err().tag,
        "InstanceDisconnected"
    );
    assert_eq!(
        app.observe(vec![]).err().unwrap().tag,
        "InstanceDisconnected"
    );
}

#[tokio::test]
async fn task_context_observes_passively_and_terminal_wait_fences_all_frames() {
    let (sender, receiver) = oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let app = App::new("task-observation", 0u64)
        .query::<Input, u64>("scaled", "Parameterized count", |state, input| {
            *state * input.amount
        })
        .command::<Empty, TaskRef>("work", "Observe from task", move |_, _, tasks| {
            let sender = sender.lock().unwrap().take().unwrap();
            Ok(tasks.spawn_with(move |context| async move {
                let observation = context.observe(vec![selected("scaled", 2)])?;
                sender.send(observation).ok().unwrap();
                context.write(|state| *state = 4).await;
                context.write(|state| *state = 5).await;
                Ok::<(), Error>(())
            }))
        })
        .build();
    let receipt = app
        .call("app.invoke", json!({"name":"work"}))
        .await
        .unwrap();
    let id = receipt["result"]["id"].as_u64().unwrap();
    let mut observation = receiver.await.unwrap();
    assert_eq!(app.task_observer().wait(id).await.unwrap().status, "done");
    let mut frames = Vec::new();
    while let Some(frame) = observation.try_next().unwrap() {
        frames.push(frame);
    }
    let revisions: Vec<_> = frames
        .iter()
        .map(|frame| frame["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, vec![1, 2, 3, 4]);
    let values: Vec<_> = frames
        .iter()
        .map(|frame| frame["queries"][0]["value"].clone())
        .collect();
    assert_eq!(values, vec![json!(0), json!(8), json!(10), json!(10)]);
}

#[tokio::test]
async fn same_revision_query_activation_publication_is_not_deduplicated() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let fetch_gate = gate.clone();
    let app = App::new("same-revision-observation", ())
        .async_query::<Input, u64, Error>("remote", "Gated source", move |_, input| {
            let gate = fetch_gate.clone();
            Fetch::new(async move {
                gate.acquire().await.unwrap().forget();
                Ok(input.amount)
            })
        })
        .build();
    let mut observation = app
        .observe(vec![
            selected("remote", 7),
            QuerySelection::Name("tasks".into()),
        ])
        .unwrap();
    let initial = observation.next().await.unwrap();
    assert_eq!(initial["revision"], 0);
    assert_eq!(initial["queries"][1]["value"], json!([]));
    app.call("app.query", json!({"name":"remote","input":{"amount":7}}))
        .await
        .unwrap();
    let activation = observation.try_next().unwrap().unwrap();
    assert_eq!(activation["revision"], 0);
    assert_eq!(activation["queries"][0], initial["queries"][0]);
    assert_eq!(activation["queries"][1]["value"][0]["status"], "pending");
    let id = activation["queries"][1]["value"][0]["id"].as_u64().unwrap();
    gate.add_permits(1);
    assert_eq!(app.task_observer().wait(id).await.unwrap().status, "done");
    let terminal = observation.try_next().unwrap().unwrap();
    assert_eq!(terminal["revision"], 1);
    assert_eq!(
        terminal["queries"][0]["value"],
        json!({"_tag":"Success","stale":false,"value":7})
    );
    assert_eq!(terminal["queries"][1]["value"][0]["status"], "done");
    assert_eq!(observation.try_next().unwrap(), None);
}
