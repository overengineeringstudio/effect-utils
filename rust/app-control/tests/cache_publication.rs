use app_control::{App, Control, Error, Fetch, TaskRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, Semaphore};

#[derive(Clone, Default)]
struct State {
    local: Vec<String>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Serialize, Deserialize, JsonSchema)]
struct View {
    left: Vec<String>,
    right: Vec<String>,
}
struct Fixture {
    app: Control<State>,
    gates: [Arc<Semaphore>; 2],
    children: oneshot::Receiver<[TaskRef; 2]>,
}
fn fixture() -> Fixture {
    let gates = [Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0))];
    let server = Arc::new(Mutex::new([Vec::<String>::new(), Vec::new()]));
    let (sender, children) = oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let mut app = App::new("atomic-cache", State::default());
    for (index, name) in ["left", "right"].into_iter().enumerate() {
        let server = server.clone();
        let gate = gates[index].clone();
        app = app.async_query::<Empty, Vec<String>, Error>(name, name, move |_, _| {
            let value = server.lock().unwrap()[index].clone();
            let gate = gate.clone();
            Fetch::new(async move {
                gate.acquire().await.unwrap().forget();
                Ok(value)
            })
        });
    }
    let app = app
        .projected_query::<Empty, (Vec<String>, Vec<String>), View>(
            "view",
            "Append optimistic values to both sources",
            &["left", "right"],
            |state, _, (mut left, mut right)| {
                left.extend(state.local.iter().cloned());
                right.extend(state.local.iter().cloned());
                View { left, right }
            },
        )
        .command::<Empty, TaskRef>("save", "Append remotely", move |_, _, tasks| {
            tasks.optimistic(|state| state.local.push("a".into()));
            let server = server.clone();
            let sender = sender.clone();
            Ok(tasks.keyed("shared").spawn_with(move |context| async move {
                *server.lock().unwrap() = [vec!["a".into()], vec!["a".into()]];
                let left = context.refetch("left", json!({}))?;
                let right = context.refetch("right", json!({}))?;
                sender
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send([left, right])
                    .unwrap();
                Ok::<(), Error>(())
            }))
        })
        .command::<Empty, TaskRef>("unrelated", "Independent task settlement", |_, _, tasks| {
            Ok(tasks.spawn(async { Ok::<(), Error>(()) }))
        })
        .build();
    Fixture {
        app,
        gates,
        children,
    }
}
async fn invoke(app: &Control<State>, name: &str) -> u64 {
    app.call("app.invoke", json!({"name":name})).await.unwrap()["result"]["id"]
        .as_u64()
        .unwrap()
}
async fn view(app: &Control<State>) -> Value {
    app.call("app.query", json!({"name":"view"})).await.unwrap()
}
async fn warm(fixture: &Fixture) {
    for gate in &fixture.gates {
        gate.add_permits(1);
    }
    view(&fixture.app).await;
    fixture.app.call("app.idle", json!({})).await.unwrap();
}
fn assert_once(value: &Value) {
    assert_eq!(value["value"]["value"], json!({"left":["a"],"right":["a"]}));
}

#[tokio::test]
async fn multiple_owned_children_publish_fresh_values_only_with_overlay_release() {
    let fixture = fixture();
    warm(&fixture).await;
    let parent = invoke(&fixture.app, "save").await;
    let [left, right] = fixture.children.await.unwrap();
    fixture.app.task_observer().wait(parent).await.unwrap();
    assert_once(&view(&fixture.app).await);
    fixture.gates[0].add_permits(1);
    fixture.app.task_observer().wait(left.id).await.unwrap();
    let held = view(&fixture.app).await;
    assert_eq!(held["value"]["_tag"], "Loading");
    assert_once(&held);
    // The completed left fetch must not leak its value through another revision.
    let unrelated = invoke(&fixture.app, "unrelated").await;
    fixture.app.task_observer().wait(unrelated).await.unwrap();
    assert_once(&view(&fixture.app).await);
    let before = view(&fixture.app).await["revision"].as_u64().unwrap();
    fixture.gates[1].add_permits(1);
    fixture.app.task_observer().wait(right.id).await.unwrap();
    let fresh = view(&fixture.app).await;
    assert_eq!(fresh["value"]["_tag"], "Success");
    assert_eq!(fresh["revision"], before + 1);
    assert_once(&fresh);
}

#[tokio::test]
async fn same_tick_fetch_and_unrelated_settlement_cannot_publish_double_applied_state() {
    let fixture = fixture();
    warm(&fixture).await;
    let parent = invoke(&fixture.app, "save").await;
    let [left, right] = fixture.children.await.unwrap();
    fixture.app.task_observer().wait(parent).await.unwrap();
    // Queue an unrelated completion alongside the first fetch, with the other
    // child deliberately held. Both completion orders must preserve one append.
    fixture.gates[0].add_permits(1);
    let unrelated = invoke(&fixture.app, "unrelated").await;
    fixture.app.task_observer().wait(left.id).await.unwrap();
    fixture.app.task_observer().wait(unrelated).await.unwrap();
    assert_once(&view(&fixture.app).await);
    fixture.gates[1].add_permits(1);
    fixture.app.task_observer().wait(right.id).await.unwrap();
    assert_once(&view(&fixture.app).await);
    fixture.app.call("app.idle", json!({})).await.unwrap();
    assert_once(&view(&fixture.app).await);
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct Intent {
    key: usize,
    value: String,
}

#[tokio::test]
async fn staged_epochs_publish_in_order_without_later_owners_extending_earlier_cohorts() {
    let server = Arc::new(Mutex::new(Vec::<String>::new()));
    let fetch_gate = Arc::new(Semaphore::new(1));
    let command_gates = [Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0))];
    let (sender, mut children) = tokio::sync::mpsc::unbounded_channel();
    let source = server.clone();
    let fetches = fetch_gate.clone();
    let commands = command_gates.clone();
    let app = App::new("ordered-epochs", State::default())
        .async_query::<Empty, Vec<String>, Error>("source", "Server truth", move |_, _| {
            let value = source.lock().unwrap().clone();
            let gate = fetches.clone();
            Fetch::new(async move {
                gate.acquire().await.unwrap().forget();
                Ok(value)
            })
        })
        .query::<Empty, Vec<String>>("local", "Pending transforms", |state, _| {
            state.local.clone()
        })
        .projected_query::<Empty, (Vec<String>,), Vec<String>>(
            "view",
            "Append pending intent",
            &["source"],
            |state, _, (mut values,)| {
                values.extend(state.local.iter().cloned());
                values
            },
        )
        .command::<Intent, TaskRef>(
            "save",
            "Persist with a gated command body",
            move |_, input, tasks| {
                let optimistic = input.value.clone();
                tasks.optimistic(move |state| state.local.push(optimistic.clone()));
                let server = server.clone();
                let commands = commands.clone();
                let sender = sender.clone();
                Ok(tasks
                    .keyed(input.key)
                    .spawn_with(move |context| async move {
                        server.lock().unwrap().push(input.value);
                        let child = context.refetch("source", json!({}))?;
                        sender.send(child).unwrap();
                        commands[input.key].acquire().await.unwrap().forget();
                        Ok::<(), Error>(())
                    }))
            },
        )
        .build();
    view(&app).await;
    app.call("app.idle", json!({})).await.unwrap();
    let first = app
        .call(
            "app.invoke",
            json!({"name":"save","input":{"key":0,"value":"a"}}),
        )
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let first_child = children.recv().await.unwrap();
    fetch_gate.add_permits(1);
    app.task_observer().wait(first_child.id).await.unwrap();
    let second = app
        .call(
            "app.invoke",
            json!({"name":"save","input":{"key":1,"value":"b"}}),
        )
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let second_child = children.recv().await.unwrap();
    fetch_gate.add_permits(1);
    app.task_observer().wait(second_child.id).await.unwrap();

    command_gates[0].add_permits(1);
    app.task_observer().wait(first).await.unwrap();
    let source = app
        .call("app.query", json!({"name":"source"}))
        .await
        .unwrap();
    assert_eq!(
        source["value"],
        json!({"_tag":"Loading","stale":true,"value":["a"]})
    );
    let local = app
        .call("app.query", json!({"name":"local"}))
        .await
        .unwrap();
    assert_eq!(local["value"], json!(["b"]));
    assert_eq!(view(&app).await["value"]["value"], json!(["a", "b"]));

    command_gates[1].add_permits(1);
    app.task_observer().wait(second).await.unwrap();
    assert_eq!(
        app.call("app.query", json!({"name":"source"}))
            .await
            .unwrap()["value"],
        json!({"_tag":"Success","stale":false,"value":["a","b"]})
    );
    assert_eq!(view(&app).await["value"]["value"], json!(["a", "b"]));
    let local = app
        .call("app.query", json!({"name":"local"}))
        .await
        .unwrap();
    assert_eq!(local["value"], json!([]));
}

#[tokio::test]
async fn refetch_successor_keeps_a_predecessor_blocked_by_its_shared_source_cohort() {
    let server = Arc::new(Mutex::new(Vec::<String>::new()));
    let fetch_gate = Arc::new(Semaphore::new(1));
    let predecessor_gate = Arc::new(Semaphore::new(0));
    let (sender, mut children) = tokio::sync::mpsc::unbounded_channel();
    let source = server.clone();
    let fetches = fetch_gate.clone();
    let predecessor = predecessor_gate.clone();
    let app = App::new("same-key-cohort-bound", State::default())
        .async_query::<Empty, Vec<String>, Error>("source", "Shared server truth", move |_, _| {
            let value = source.lock().unwrap().clone();
            let gate = fetches.clone();
            Fetch::new(async move {
                gate.acquire().await.unwrap().forget();
                Ok(value)
            })
        })
        .projected_query::<Empty, (Vec<String>,), Vec<String>>(
            "view",
            "Append task-owned intent",
            &["source"],
            |state, _, (mut values,)| {
                values.extend(state.local.iter().cloned());
                values
            },
        )
        .command::<Intent, TaskRef>("save", "Persist and refetch", move |_, input, tasks| {
            let optimistic = input.value.clone();
            tasks.optimistic(move |state| state.local.push(optimistic.clone()));
            let server = server.clone();
            let predecessor = predecessor.clone();
            let sender = sender.clone();
            Ok(tasks
                .keyed(input.key)
                .spawn_with(move |context| async move {
                    let gated = input.value == "q";
                    server.lock().unwrap().push(input.value);
                    let child = context.refetch("source", json!({}))?;
                    sender.send(child).unwrap();
                    if gated {
                        predecessor.acquire().await.unwrap().forget();
                    }
                    Ok::<(), Error>(())
                }))
        })
        .build();
    view(&app).await;
    app.call("app.idle", json!({})).await.unwrap();
    let q = app
        .call(
            "app.invoke",
            json!({"name":"save","input":{"key":0,"value":"q"}}),
        )
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let q_child = children.recv().await.unwrap();
    let p = app
        .call(
            "app.invoke",
            json!({"name":"save","input":{"key":1,"value":"p"}}),
        )
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let p_child = children.recv().await.unwrap();
    app.task_observer().wait(p).await.unwrap();
    fetch_gate.add_permits(2);
    app.task_observer().wait(q_child.id).await.unwrap();
    app.task_observer().wait(p_child.id).await.unwrap();
    assert_eq!(view(&app).await["value"]["value"], json!(["q", "p"]));
    let mut observation = app
        .observe(vec![app_control::QuerySelection::Name("view".into())])
        .unwrap();

    let n = app
        .call(
            "app.invoke",
            json!({"name":"save","input":{"key":1,"value":"n"}}),
        )
        .await
        .unwrap()["result"]["id"]
        .as_u64()
        .unwrap();
    let n_child = children.recv().await.unwrap();
    app.task_observer().wait(n).await.unwrap();
    fetch_gate.add_permits(1);
    app.task_observer().wait(n_child.id).await.unwrap();
    let held = view(&app).await;
    assert_eq!(held["value"]["_tag"], "Loading");
    assert_eq!(held["value"]["value"], json!(["q", "p", "n"]));
    predecessor_gate.add_permits(1);
    app.task_observer().wait(q).await.unwrap();
    let fresh = view(&app).await;
    assert_eq!(fresh["value"]["_tag"], "Success");
    assert_eq!(fresh["value"]["value"], json!(["q", "p", "n"]));
    let mut frames = 0;
    while let Some(frame) = observation.try_next().unwrap() {
        let values = frame["queries"][0]["value"]["value"].as_array().unwrap();
        assert!(
            values.contains(&json!("p")),
            "predecessor vanished: {frame}"
        );
        frames += 1;
    }
    assert!(frames > 1);
}
