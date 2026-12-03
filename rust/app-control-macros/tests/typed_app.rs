#![allow(unexpected_cfgs)]

use app_control::serde_json::{self, json};
use app_control::{app, Fetch, Result, TaskRef, Tasks};

struct Notebook {
    lines: Vec<String>,
}

#[app(name = "notebook")]
impl Notebook {
    /// Read all rendered lines.
    fn lines(&self) -> Vec<String> {
        self.lines.clone()
    }

    /// Count all rendered lines.
    fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Append a rendered line.
    fn append_line(&mut self, line_text: String) {
        self.lines.push(line_text);
    }

    /// Reject a domain command without committing.
    fn reject(&mut self) -> Result<()> {
        Err(app_control::Error::new("Rejected", "not accepted"))
    }

    /// Load a server-backed detail independently of the rendered frame.
    #[query(refetch = "reload")]
    fn detail(&self, id: String) -> Fetch<String> {
        Fetch::new(async move { Ok(format!("detail:{id}")) })
    }

    /// Observe one tracked task without exposing the runtime context on the wire.
    fn task_outcome(
        &self,
        task_id: u64,
        observer: &app_control::TaskObserver<Self>,
    ) -> Fetch<String> {
        let observer = observer.clone();
        Fetch::new(async move { Ok(observer.wait(task_id).await?.status) })
    }

    /// Commit a rendered line from a tracked task.
    fn deliver(&mut self, tasks: &mut Tasks<Self>, line_text: String) -> TaskRef {
        tasks.spawn_with(move |app| async move {
            app.commit(move |state| state.lines.push(line_text)).await;
            Ok::<(), app_control::Error>(())
        })
    }
}

fn notebook() -> NotebookApp {
    Notebook { lines: Vec::new() }.into_app()
}

#[tokio::test]
async fn typed_methods_frames_watch_and_schema_share_the_real_runtime() {
    let app = notebook();
    let mut watch = app.watch();
    let initial: NotebookFrame = watch.borrow();
    assert_eq!(initial.revision, 0);
    assert_eq!(
        initial
            .queries
            .iter()
            .find(|entry| entry.name == "lineCount")
            .unwrap()
            .value,
        0
    );
    let receipt = app.append_line("hello".into()).await.unwrap();
    assert_eq!(receipt.revision, 1);
    watch.changed().await.unwrap();
    let committed = watch.borrow();
    assert_eq!(committed.revision, receipt.revision);
    assert_eq!(
        committed
            .queries
            .iter()
            .find(|entry| entry.name == "lines")
            .unwrap()
            .value,
        json!(["hello"])
    );
    let frame = app.snapshot().await.unwrap();
    assert_eq!(frame.revision, committed.revision);
    assert_eq!(app.lines().await.unwrap().value, ["hello"]);
    assert_eq!(app.clone().line_count().await.unwrap().value, 1);
    let description = app.rpc("app.describe", json!({})).await.unwrap();
    let ops = description["ops"].as_array().unwrap();
    let append = ops.iter().find(|op| op["name"] == "appendLine").unwrap();
    assert_eq!(append["description"], "Append a rendered line.");
    assert_eq!(append["input"]["additionalProperties"], false);
    assert!(append["input"]["properties"]["lineText"].is_object());
    assert!(!append["examples"].as_array().unwrap().is_empty());
    let deliver = ops.iter().find(|op| op["name"] == "deliver").unwrap();
    let reload = ops.iter().find(|op| op["name"] == "reload").unwrap();
    assert_eq!(reload["refetches"], "detail");
    assert!(!description["build"]["machineVersion"]
        .as_str()
        .unwrap()
        .is_empty());
    assert!(deliver["input"]["properties"].get("tasks").is_none());
    let serialized = serde_json::to_value(frame).unwrap();
    let entries = serialized["queries"].as_array().unwrap();
    assert!(!entries.iter().any(|entry| entry["name"] == "detail"));
    assert!(entries.iter().any(|entry| entry["name"] == "lineCount"
        && entry["input"] == json!({})
        && entry["value"] == 1));
}

#[tokio::test]
async fn no_input_and_command_inputs_reject_unknown_fields() {
    let app = notebook();
    assert!(serde_json::from_value::<NotebookLinesInput>(json!({"extra": true})).is_err());
    assert!(serde_json::from_value::<NotebookLinesInput>(json!(null)).is_err());
    assert!(
        serde_json::from_value::<NotebookAppendLineInput>(json!({"line_text": "bad"})).is_err()
    );
    let typescript = app.typescript().await.unwrap();
    assert!(typescript.contains("appendLine"));
    assert!(typescript.contains("appSnapshot"));
    let error = app
        .rpc(
            "app.invoke",
            json!({"name": "appendLine", "input": {"lineText": "hello", "extra": true}}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.tag, "InvalidInput");
    assert_eq!(app.snapshot().await.unwrap().revision, 0);
    assert_eq!(app.reject().await.unwrap_err().tag, "TaskFailed");
    assert_eq!(app.snapshot().await.unwrap().revision, 0);
}

#[tokio::test]
async fn async_queries_and_generated_refetch_helpers_use_tracked_tasks() {
    let app = notebook();
    let first = serde_json::to_value(app.detail("one".into()).await.unwrap()).unwrap();
    assert_eq!(first["value"]["_tag"], "Loading");
    assert_eq!(first["value"]["stale"], false);
    app.rpc("app.idle", json!({})).await.unwrap();
    let loaded = serde_json::to_value(app.detail("one".into()).await.unwrap()).unwrap();
    assert_eq!(loaded["value"]["_tag"], "Success");
    assert_eq!(loaded["value"]["value"], "detail:one");
    let task = app.reload("one".into()).await.unwrap().result;
    assert!(task.id > 0);
    app.rpc("app.idle", json!({})).await.unwrap();
    let loaded = serde_json::to_value(app.detail("one".into()).await.unwrap()).unwrap();
    assert_eq!(loaded["value"]["value"], "detail:one");
    let task = app.deliver("from-task".into()).await.unwrap().result;
    assert_eq!(task.name, "deliver");
    app.rpc("app.idle", json!({})).await.unwrap();
    assert_eq!(app.lines().await.unwrap().value, ["from-task"]);
}

#[tokio::test]
async fn async_query_context_observes_tasks_without_becoming_a_wire_input() {
    let app = notebook();
    let description = app.rpc("app.describe", json!({})).await.unwrap();
    let outcome = description["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "taskOutcome")
        .unwrap();
    assert_eq!(outcome["kind"], "query");
    assert!(outcome["input"]["properties"]["taskId"].is_object());
    assert!(outcome["input"]["properties"].get("control").is_none());
    let input = NotebookTaskOutcomeInput { task_id: 1 };
    assert_eq!(serde_json::to_value(input).unwrap(), json!({"taskId": 1}));
    assert!(serde_json::from_value::<NotebookTaskOutcomeInput>(
        json!({"taskId": 1, "control": {}})
    )
    .is_err());

    let task = app.deliver("observed".into()).await.unwrap().result;
    let first = serde_json::to_value(app.task_outcome(task.id).await.unwrap()).unwrap();
    assert_eq!(first["value"]["_tag"], "Loading");
    app.rpc("app.idle", json!({})).await.unwrap();
    let settled = serde_json::to_value(app.task_outcome(task.id).await.unwrap()).unwrap();
    assert_eq!(settled["value"]["_tag"], "Success");
    assert_eq!(settled["value"]["value"], "done");
}
