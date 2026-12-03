#![forbid(unsafe_code)]
//! Typed application control. Commands publish one atomic projection frame; futures run outside transactions.
//!
//! Ops-only `#[app]` implementations infer queries from `&self`, commands from
//! `&mut self`, and asynchronous queries from `Fetch<T, E>`. Tasks inherit the
//! command name; `tasks.keyed(key).rollback(change).spawn(future)` joins pending
//! work with the identical command input, queues changed input behind its
//! predecessor, and commits rollback before publishing failure.
//! `tasks.optimistic(transform)` attaches a replayable state transform to the
//! next task spawned by the command: reads see committed state plus pending
//! overlays in issue order, while commands and `TaskApp::commit` change only
//! committed state. An overlay leaves with its authoritative commit or child
//! refetch publication, never later than a same-key successor. Keyed tasks expose
//! `TaskApp::idempotency_key`, reused only when an identical intent is reissued
//! after failure. Use `spawn_with` for commits or tracked child refetches.
//! Snapshot frames carry `{name,input,value}` arrays under one revision, including
//! the built-in `tasks` query (latest outcome per command/key). Native hosts own
//! application lifetime; dropping developer transport does not stop app work.
pub use app_control_macros::app;
use futures_util::FutureExt;
use schemars::{schema_for, JsonSchema};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    marker::PhantomData,
    ops::Deref,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
pub use {schemars, serde, serde_json};

pub mod host;
pub use host::DevSession;
mod outcomes;
mod transport;
mod typescript;
pub use outcomes::TaskObserver;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Error {
    pub tag: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
impl Error {
    pub fn new(tag: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            message: message.into(),
            data: None,
        }
    }
    /// Convert a serde internally tagged error without losing its domain fields.
    pub fn from_tagged<E: Serialize + std::fmt::Display>(error: E) -> Self {
        let message = error.to_string();
        let data = encode(&error);
        if let Some(fields) = data.as_object() {
            if fields.contains_key("tag")
                && fields.contains_key("message")
                && fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "tag" | "message" | "data"))
            {
                return Self {
                    tag: fields["tag"].as_str().unwrap_or("Error").into(),
                    message: fields["message"].as_str().unwrap_or(&message).into(),
                    data: fields.get("data").filter(|v| !v.is_null()).cloned(),
                };
            }
        }
        let Some(tag) = data
            .get("_tag")
            .or_else(|| data.get("tag"))
            .and_then(Value::as_str)
        else {
            return Self::new("TaskFailed", message);
        };
        Self {
            tag: tag.to_owned(),
            message,
            data: Some(data),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.tag, self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T, E = Error> = std::result::Result<T, E>;
pub struct Fetch<T, E = Error>(Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'static>>);
impl<T, E> Fetch<T, E> {
    pub fn new(future: impl Future<Output = Result<T, E>> + Send + 'static) -> Self {
        Self(Box::pin(future))
    }
}
impl<T, E> Future for Fetch<T, E> {
    type Output = Result<T, E>;
    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}
fn invalid(s: impl Into<String>) -> Error {
    Error::new("InvalidInput", s)
}
fn encode<T: Serialize>(v: T) -> Value {
    serde_json::to_value(v).expect("application value must serialize to JSON")
}
fn decode<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| invalid(e.to_string()))
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("required" = ["value", "revision"]))]
pub struct QueryReceipt<T> {
    pub value: T,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("required" = ["result", "revision"]))]
pub struct CommandReceipt<T> {
    pub result: T,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queries: Option<Vec<SnapshotEntry>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskRef {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[schemars(length(min = 1))]
    pub name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: u64,
    pub name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip)]
    parent: Option<u64>,
    #[serde(skip)]
    owner: u64,
    #[serde(skip)]
    latest: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotEntry {
    pub name: String,
    pub input: Value,
    pub value: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum QuerySelection {
    Name(String),
    Input { name: String, input: Value },
}
impl QuerySelection {
    fn name(&self) -> &str {
        match self {
            Self::Name(n) | Self::Input { name: n, .. } => n,
        }
    }
    fn input(&self) -> Value {
        match self {
            Self::Name(_) => json!({}),
            Self::Input { input, .. } => input.clone(),
        }
    }
}

mod async_value;
pub use async_value::AsyncValue;

type Query<S> = Box<dyn Fn(&S, Value) -> Result<Value> + Send + Sync>;
type Command<S> = Box<dyn Fn(&mut S, Value, &mut Tasks<S>) -> Result<Value> + Send + Sync>;
type Loader<S> = Box<dyn Fn(&S, Value, &TaskObserver<S>) -> Result<Fetch<Value>> + Send + Sync>;
type Projection<S> = Box<dyn Fn(&S, Value, Value) -> Result<Value> + Send + Sync>;
enum Handler<S> {
    Query(Query<S>),
    Command(Command<S>),
    Async(Loader<S>),
    Projected {
        sources: Arc<[String]>,
        select: Projection<S>,
    },
}
struct Op<S> {
    description: Value,
    validator: jsonschema::Validator,
    no_input: bool,
    /// Fallible synchronous queries cannot be forced into the published frame.
    fallible: bool,
    /// Error schema inferred from the handler's own explicit error type.
    errors: Option<Value>,
    errors_validator: Option<jsonschema::Validator>,
    handler: Handler<S>,
}
pub struct App<S> {
    name: String,
    state: S,
    ops: BTreeMap<String, Op<S>>,
    errors: Option<Value>,
    operation_errors: BTreeMap<String, Value>,
}
impl<S: Send + 'static> App<S> {
    pub fn new(name: &str, state: S) -> Self {
        assert!(!name.is_empty());
        Self {
            name: name.into(),
            state,
            ops: BTreeMap::new(),
            errors: None,
            operation_errors: BTreeMap::new(),
        }
    }
    /// Default error schema for commands, fallible queries and async queries whose
    /// handler names no explicit error type. Resolved at `build`, independent of order.
    pub fn errors<E: JsonSchema + 'static>(mut self) -> Self {
        assert!(self.errors.is_none(), "application errors declared twice");
        self.errors = Some(encode(schema_for!(E)));
        self
    }
    /// Per-operation error schema; wins over inferred and application defaults.
    pub fn operation_errors<E: JsonSchema + 'static>(mut self, name: &str) -> Self {
        assert!(
            self.operation_errors
                .insert(name.into(), encode(schema_for!(E)))
                .is_none(),
            "operation errors for {name} declared twice"
        );
        self
    }
    fn insert<I: Serialize + DeserializeOwned + JsonSchema, O: JsonSchema>(
        &mut self,
        name: &str,
        description: &str,
        kind: &str,
        handler: Handler<S>,
    ) {
        assert_ne!(name, "tasks", "tasks is a built-in query");
        let input = encode(schema_for!(I));
        let output = if kind == "command" {
            encode(schema_for!(CommandReceipt<O>))
        } else {
            encode(schema_for!(QueryReceipt<O>))
        };
        let validator = jsonschema::validator_for(&input).expect("valid input JSON Schema");
        let example = example(&input, &input, 0)
            .expect("input schema needs a generatable example or default");
        assert!(
            validator.is_valid(&example),
            "generated input example for {name} is invalid: {example}"
        );
        let text = if description.trim().is_empty() {
            eprintln!("app-control: missing description for {name}; using its name");
            humanize(name)
        } else {
            description.to_owned()
        };
        let no_input = input["type"] == "object"
            && input
                .get("properties")
                .and_then(Value::as_object)
                .is_none_or(|p| p.is_empty());
        let op = Op {
            description: json!({"name":name,"kind":kind,"effect":if kind=="command"{"write"}else{"read"},"description":text,"input":input,"output":output,"examples":[{"input":example}]}),
            validator,
            no_input,
            fallible: false,
            errors: None,
            errors_validator: None,
            handler,
        };
        assert!(
            self.ops.insert(name.into(), op).is_none(),
            "duplicate operation {name}"
        );
    }
    pub fn query<I, O>(
        mut self,
        name: &str,
        description: &str,
        run: impl Fn(&S, I) -> O + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + 'static,
    {
        self.insert::<I, O>(
            name,
            description,
            "query",
            Handler::Query(Box::new(move |s, i| Ok(encode(run(s, decode(i)?))))),
        );
        self
    }
    /// Synchronous query that can fail; it is read on demand and never forced into frames.
    pub fn fallible_query<I, O>(
        mut self,
        name: &str,
        description: &str,
        run: impl Fn(&S, I) -> Result<O> + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + 'static,
    {
        self.insert::<I, O>(
            name,
            description,
            "query",
            Handler::Query(Box::new(move |s, i| run(s, decode(i)?).map(encode))),
        );
        self.ops.get_mut(name).expect("inserted query").fallible = true;
        self
    }
    pub fn command<I, O>(
        mut self,
        name: &str,
        description: &str,
        run: impl Fn(&mut S, I, &mut Tasks<S>) -> Result<O> + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + 'static,
    {
        self.insert::<I, O>(
            name,
            description,
            "command",
            Handler::Command(Box::new(move |s, i, t| run(s, decode(i)?, t).map(encode))),
        );
        self
    }
    pub fn async_query<I, O, E>(
        self,
        name: &str,
        description: &str,
        run: impl Fn(&S, I) -> Fetch<O, E> + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + Send + 'static,
        E: Serialize + std::fmt::Display + JsonSchema + Send + 'static,
    {
        self.async_query_with(name, description, move |state, input, _| run(state, input))
    }
    /// Fetch loaders receive only weak, asynchronous task observation, never app control.
    pub fn async_query_with<I, O, E>(
        mut self,
        name: &str,
        description: &str,
        run: impl Fn(&S, I, &TaskObserver<S>) -> Fetch<O, E> + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + Send + 'static,
        E: Serialize + std::fmt::Display + JsonSchema + Send + 'static,
    {
        self.insert::<I, AsyncValue<O>>(
            name,
            description,
            "query",
            Handler::Async(Box::new(move |s, i, observer| {
                let fetch = run(s, decode(i)?, observer);
                Ok(Fetch::new(async move {
                    fetch.await.map(encode).map_err(Error::from_tagged)
                }))
            })),
        );
        // The generic `Error` means "no explicit error type", so the app default applies.
        if TypeId::of::<E>() != TypeId::of::<Error>() {
            self.ops.get_mut(name).expect("inserted query").errors = Some(encode(schema_for!(E)));
        }
        self
    }
    pub fn refetch_command<I>(mut self, name: &str, description: &str, query: &str) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
    {
        let source = query.to_owned();
        self = self.command(name, description, move |_: &mut S, input: I, tasks| {
            Ok(tasks.refetch(&source, encode(input)))
        });
        self.ops
            .get_mut(name)
            .expect("inserted command")
            .description["refetches"] = json!(query);
        self
    }
    /// Projects original async source values against the same committed state as the receipt.
    /// Sources retain their cache, task and refetch identities; projections own no cache.
    pub fn projected_query<I, V, O>(
        mut self,
        name: &str,
        description: &str,
        sources: &[&str],
        select: impl Fn(&S, I, V) -> O + Send + Sync + 'static,
    ) -> Self
    where
        I: Serialize + DeserializeOwned + JsonSchema + 'static,
        V: DeserializeOwned + 'static,
        O: Serialize + DeserializeOwned + JsonSchema + 'static,
    {
        assert!(
            !sources.is_empty(),
            "projected query {name} needs at least one async source"
        );
        self.insert::<I, AsyncValue<O>>(
            name,
            description,
            "query",
            Handler::Projected {
                sources: sources.iter().map(|name| (*name).to_owned()).collect(),
                select: Box::new(move |state, input, values| {
                    Ok(encode(select(state, decode(input)?, decode(values)?)))
                }),
            },
        );
        self
    }
    pub fn build(mut self) -> Control<S> {
        for name in self.operation_errors.keys() {
            assert!(
                self.ops.contains_key(name),
                "operation errors name unknown operation {name}"
            );
        }
        // Override > handler's explicit type > app default; absent declarations are closed.
        for (name, op) in &mut self.ops {
            let defaulted = match op.handler {
                Handler::Command(_) | Handler::Async(_) => true,
                Handler::Query(_) => op.fallible,
                Handler::Projected { .. } => false,
            };
            let errors = self
                .operation_errors
                .get(name)
                .or(op.errors.as_ref())
                .or(self.errors.as_ref().filter(|_| defaulted))
                .cloned();
            if let Some(errors) = errors {
                if errors == Value::Bool(false)
                    || errors.get("not").is_some_and(|schema| {
                        schema == &Value::Bool(true)
                            || schema.as_object().is_some_and(|value| value.is_empty())
                    })
                {
                    continue;
                }
                op.errors_validator =
                    Some(jsonschema::validator_for(&errors).expect("valid errors JSON Schema"));
                op.description["errors"] = errors;
            }
        }
        for (name, op) in &self.ops {
            if let Handler::Projected { sources, .. } = &op.handler {
                for source in sources.iter() {
                    assert!(
                        self.ops
                            .get(source)
                            .is_some_and(|op| matches!(op.handler, Handler::Async(_))),
                        "projected query {name} source {source} must name an existing async query"
                    );
                }
            }
        }
        let mut description = json!({"app":self.name,"protocolVersion":3,"build":{"displayVersion":format!("{} dev",self.name)},"capabilities":["v3.1","app.snapshot","app.idle","app.tasks","app.wait","app.subscribe","returnQueries","app.logs"],"ops":self.ops.values().map(|o|&o.description).collect::<Vec<_>>()});
        description["ops"].as_array_mut().expect("operation list").push(json!({
            "name":"tasks","kind":"query","effect":"read","description":"Latest task outcome per command and key",
            "input":{"type":"object","additionalProperties":false,"properties":{}},
            "output":encode(schema_for!(QueryReceipt<Vec<Task>>)),"examples":[{"input":{}}]
        }));
        let hash = canonical(&description)
            .bytes()
            .fold(0xcbf29ce484222325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
        description["build"]["machineVersion"] = json!(format!(
            "{}-{}",
            std::env::var("APPCTL_BUILD_ID").unwrap_or("dev".into()),
            &format!("{hash:016x}")[..12]
        ));
        let mut inner = Inner {
            state: self.state,
            ops: self.ops,
            description,
            revision: 0,
            tasks: vec![],
            next_task: 0,
            settled_tasks: VecDeque::with_capacity(100),
            completions: BTreeMap::new(),
            workers: BTreeMap::new(),
            polls: Vec::new(),
            closed: false,
            cache: BTreeMap::new(),
            overlays: Vec::new(),
            rollbacks: BTreeMap::new(),
            intents: BTreeMap::new(),
            logs: VecDeque::new(),
            sequence: 0,
        };
        let frame = inner.frame();
        let (frames, _) = watch::channel(frame);
        let (events, _) = watch::channel(0);
        // Force all projections before exposing the first handle.
        inner.revision = 0;
        Control {
            shared: Arc::new(Shared {
                inner: Mutex::new(inner),
                frames,
                events,
                observers: Mutex::new(observe::Registry::default()),
            }),
        }
    }
}
fn humanize(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| (k, canonical(v)))
                .collect::<BTreeMap<_, _>>()
                .iter()
                .map(|(k, v)| format!("{}:{v}", encode(k)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        _ => v.to_string(),
    }
}
fn example(s: &Value, root: &Value, depth: usize) -> Option<Value> {
    if depth > 40 {
        return None;
    }
    if let Some(v) = s
        .get("examples")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return Some(v.clone());
    }
    if let Some(v) = s.get("default").or_else(|| s.get("const")) {
        return Some(v.clone());
    }
    if let Some(v) = s
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return Some(v.clone());
    }
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        return example(root.pointer(r.strip_prefix('#')?)?, root, depth + 1);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(a) = s.get(key).and_then(Value::as_array) {
            return a.iter().find_map(|s| example(s, root, depth + 1));
        }
    }
    match s["type"].as_str().or_else(|| {
        s["type"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
    }) {
        Some("object") => {
            let mut o = serde_json::Map::new();
            if let Some(p) = s["properties"].as_object() {
                for (k, v) in p {
                    if s["required"]
                        .as_array()
                        .is_some_and(|r| r.contains(&json!(k)))
                    {
                        o.insert(k.clone(), example(v, root, depth + 1)?);
                    }
                }
            }
            Some(Value::Object(o))
        }
        Some("string") => Some(json!(
            "x".repeat(s["minLength"].as_u64().unwrap_or(1) as usize)
        )),
        Some("integer" | "number") => Some(s.get("minimum").cloned().unwrap_or(json!(0))),
        Some("boolean") => Some(json!(false)),
        Some("null") => Some(Value::Null),
        Some("array") => Some(Value::Array(
            (0..s["minItems"].as_u64().unwrap_or(0))
                .map(|_| example(&s["items"], root, depth + 1))
                .collect::<Option<Vec<_>>>()?,
        )),
        _ => Some(json!({})),
    }
}

mod observe;
pub use observe::Observation;
mod cache;
struct Cache {
    value: Value,
    previous: Option<Value>,
    generation: u64,
    pending_epoch: Option<u64>,
    staged: VecDeque<Publication>,
}
struct Publication {
    epoch: u64,
    result: Result<Value>,
}
type Transform<S> = Box<dyn Fn(&mut S) + Send>;
/// Replayable optimistic transforms owned by exactly one task.
struct Overlay<S> {
    task: u64,
    scope: u64,
    clone: fn(&S) -> S,
    transforms: Vec<Transform<S>>,
    work_pending: bool,
    fetches: BTreeMap<String, Vec<u64>>,
}
/// Latest keyed intent: the full canonical command input and its idempotency key.
#[derive(Clone)]
struct Intent {
    input: String,
    idempotency_key: String,
    scope: u64,
    task: u64,
}
/// Committed state, or a clone with every pending overlay replayed in issue order.
enum View<'a, S> {
    Committed(&'a S),
    Overlaid(S),
}
impl<S> Deref for View<'_, S> {
    type Target = S;
    fn deref(&self) -> &S {
        match self {
            Self::Committed(state) => state,
            Self::Overlaid(state) => state,
        }
    }
}
struct Inner<S> {
    state: S,
    ops: BTreeMap<String, Op<S>>,
    description: Value,
    revision: u64,
    tasks: Vec<Task>,
    next_task: u64,
    settled_tasks: VecDeque<u64>,
    completions: BTreeMap<u64, watch::Sender<Option<Task>>>,
    workers: BTreeMap<u64, tokio::task::AbortHandle>,
    polls: Vec<tokio::task::AbortHandle>,
    closed: bool,
    cache: BTreeMap<String, Cache>,
    overlays: Vec<Overlay<S>>,
    rollbacks: BTreeMap<u64, Rollback<S>>,
    /// Keyed by command name and canonical task key.
    intents: BTreeMap<(String, String), Intent>,
    logs: VecDeque<Value>,
    sequence: u64,
}
impl<S> Inner<S> {
    fn view(&self) -> View<'_, S> {
        let Some(first) = self.overlays.first() else {
            return View::Committed(&self.state);
        };
        let mut state = (first.clone)(&self.state);
        for overlay in &self.overlays {
            for transform in &overlay.transforms {
                transform(&mut state);
            }
        }
        View::Overlaid(state)
    }
    fn operation_error(&self, name: &str, error: Error) -> Error {
        if self
            .ops
            .get(name)
            .and_then(|op| op.errors_validator.as_ref())
            .is_some_and(|validator| {
                error
                    .data
                    .as_ref()
                    .is_some_and(|data| validator.is_valid(data))
                    || validator.is_valid(&encode(&error))
            })
        {
            error
        } else {
            Error::new("TaskFailed", error.message)
        }
    }
    fn settled(&mut self, id: u64, source: Option<&str>) {
        self.notify_outcome(id);
        let task = self
            .tasks
            .iter()
            .find(|task| task.id == id)
            .expect("recorded task");
        let failed = task.error.is_some() && task.parent.is_none();
        if let Some(overlay) = self.overlays.iter_mut().find(|overlay| overlay.task == id) {
            overlay.work_pending = false;
        }
        self.release_overlays(None, failed.then_some(id), source);
        if self.settled_tasks.len() == 100 {
            let expired = self
                .settled_tasks
                .pop_front()
                .expect("full settlement history");
            self.tasks.retain(|task| task.id != expired || task.latest);
        }
        self.settled_tasks.push_back(id);
    }
    fn notify_outcome(&mut self, id: u64) {
        if let Some(sender) = self.completions.remove(&id) {
            if sender.receiver_count() > 0 {
                let task = self
                    .tasks
                    .iter()
                    .find(|task| task.id == id)
                    .expect("recorded outcome");
                sender.send_replace(Some(task.clone()));
            }
        }
    }
    fn frame(&self) -> Value {
        let view = self.view();
        let queries=self.ops.iter().filter_map(|(name,op)|match &op.handler {
            Handler::Query(f) if op.no_input && !op.fallible=>Some(json!({"name":name,"input":{},"value":f(&*view,json!({})).expect("no-input projection")})),_=>None
        }).chain(std::iter::once(json!({"name":"tasks","input":{},"value":self.latest_tasks()}))).collect::<Vec<_>>();
        json!({"revision":self.revision,"queries":queries})
    }
    fn latest_tasks(&self) -> Vec<&Task> {
        let mut latest = BTreeMap::new();
        for task in self.tasks.iter().filter(|task| task.parent.is_none()) {
            latest.insert((task.name.clone(), task.key.as_ref().map(canonical)), task);
        }
        latest.into_values().collect()
    }
    fn names(&self, names: &[QuerySelection]) -> Result<()> {
        for selection in names {
            let name = selection.name();
            if name == "tasks" {
                if selection.input() != json!({}) {
                    return Err(invalid("tasks takes no input"));
                }
                continue;
            }
            let op = self
                .ops
                .get(name)
                .ok_or_else(|| Error::new("UnknownOp", name))?;
            if matches!(op.handler, Handler::Command(_)) {
                return Err(Error::new("UnknownOp", name));
            }
            op.validator
                .validate(&selection.input())
                .map_err(|e| invalid(e.to_string()))?;
        }
        Ok(())
    }
    fn value(&self, name: &str, input: Value) -> Result<Value> {
        self.value_in(&self.view(), name, input)
    }
    fn value_in(&self, state: &S, name: &str, input: Value) -> Result<Value> {
        if name == "tasks" {
            return Ok(encode(self.latest_tasks()));
        }
        match &self.ops[name].handler {
            Handler::Query(f) => f(state, input).map_err(|error| self.operation_error(name, error)),
            Handler::Async(_) => Ok(self
                .cache
                .get(&format!("{name}:{}", canonical(&input)))
                .map(|c| c.value.clone())
                .unwrap_or_else(|| json!({"_tag":"Loading","stale":false}))),
            Handler::Projected { sources, select } => {
                let states = sources
                    .iter()
                    .map(|n| self.value_in(state, n, input.clone()))
                    .collect::<Result<Vec<_>>>()?;
                let failed = states.iter().any(|state| state["_tag"] == "Failure");
                let error = states
                    .iter()
                    .filter(|state| !failed || state["_tag"] == "Failure")
                    .find_map(|state| state.get("error"))
                    .cloned();
                if states.iter().any(|s| s.get("value").is_none()) {
                    let mut value =
                        json!({"_tag":if failed {"Failure"} else {"Loading"},"stale":false});
                    if let Some(error) = error {
                        value["error"] = error;
                    }
                    return Ok(value);
                }
                let value = select(
                    state,
                    input,
                    Value::Array(states.iter().map(|s| s["value"].clone()).collect()),
                )?;
                Ok(if states.iter().any(|s| s["_tag"] == "Failure") {
                    json!({"_tag":"Failure","stale":true,"value":value,"error":error})
                } else if states.iter().any(|s| s["_tag"] == "Loading") {
                    let mut v = json!({"_tag":"Loading","stale":true,"value":value});
                    if let Some(e) = error {
                        v["error"] = e;
                    }
                    v
                } else {
                    json!({"_tag":"Success","stale":false,"value":value})
                })
            }
            Handler::Command(_) => Err(Error::new("UnknownOp", name)),
        }
    }
    fn projections(&self, names: &[QuerySelection]) -> Result<Value> {
        self.names(names)?;
        let view = self.view();
        names.iter().map(|s|Ok(json!({"name":s.name(),"input":s.input(),"value":self.value_in(&view,s.name(),s.input())?}))).collect::<Result<Vec<_>>>().map(Value::Array)
    }
    fn log(&mut self, method: &str, p: &Value, error: Option<&Error>) {
        self.sequence += 1;
        let mut v = json!({"sequence":self.sequence,"time":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),"method":method});
        if let Some(name) = p.get("name").or_else(|| p.get("query")) {
            v["name"] = name.clone();
        }
        if let Some(e) = error {
            v["tag"] = json!(e.tag);
        }
        self.logs.push_back(v);
        if self.logs.len() > 200 {
            self.logs.pop_front();
        }
    }
}
struct Shared<S> {
    inner: Mutex<Inner<S>>,
    frames: watch::Sender<Value>,
    events: watch::Sender<u64>,
    observers: Mutex<observe::Registry>,
}
impl<S> Shared<S> {
    fn lock(&self) -> MutexGuard<'_, Inner<S>> {
        self.inner.lock().expect("application state lock poisoned")
    }
    fn publish(&self, g: &Inner<S>) {
        self.frames.send_replace(g.frame());
        self.events.send_modify(|e| *e += 1);
        self.publish_observations(g);
    }
}
pub struct Control<S> {
    shared: Arc<Shared<S>>,
}
impl<S> Clone for Control<S> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
        }
    }
}
pub struct Watch<T> {
    rx: watch::Receiver<Value>,
    marker: PhantomData<T>,
}
impl<T: DeserializeOwned> Watch<T> {
    pub fn borrow(&self) -> T {
        serde_json::from_value(self.rx.borrow().clone())
            .expect("typed frame schema does not match registered projections")
    }
    pub async fn changed(&mut self) -> Result<()> {
        self.rx
            .changed()
            .await
            .map_err(|_| Error::new("InstanceDisconnected", "frame source closed"))?;
        serde_json::from_value::<T>(self.rx.borrow().clone())
            .map_err(|e| Error::new("InternalError", e.to_string()))?;
        Ok(())
    }
}
type Job<S> = Box<dyn FnOnce(TaskApp<S>) -> Fetch<Value> + Send>;
type Rollback<S> = Box<dyn FnOnce(&mut S) + Send>;
/// Launch-time facts of one tracked task.
#[derive(Default)]
struct Flight {
    /// Same-key predecessor that must settle before this task's work starts.
    after: Option<u64>,
    idempotency_key: Option<String>,
    scope: Option<u64>,
}
enum Work<S> {
    Job {
        reference: TaskRef,
        key: Option<Value>,
        rollback: Option<Rollback<S>>,
        overlay: Option<Overlay<S>>,
        intent: Option<(String, Intent)>,
        flight: Flight,
        job: Job<S>,
    },
    Duplicate(Option<Rollback<S>>),
    Refetch {
        reference: TaskRef,
        query: String,
        input: Value,
    },
}
pub struct Tasks<S> {
    next: u64,
    command: String,
    /// Canonical full command input: the intent identity of keyed tasks.
    input: String,
    /// Latest intent and its task status per canonical key of this command.
    intents: BTreeMap<String, (Intent, String)>,
    optimistic: Option<Overlay<S>>,
    work: Vec<Work<S>>,
}
pub struct TaskBuilder<'a, S> {
    tasks: &'a mut Tasks<S>,
    key: Option<Value>,
    rollback: Option<Rollback<S>>,
}
fn fresh_idempotency_key() -> String {
    uuid::Uuid::new_v4().to_string()
}
impl<S: Send + 'static> Tasks<S> {
    fn reference(&mut self, name: &str) -> TaskRef {
        assert!(!name.is_empty(), "task name must be nonempty");
        self.next += 1;
        TaskRef {
            id: self.next,
            name: name.into(),
        }
    }
    /// Stages a replayable transform for the next task this command spawns. Reads replay
    /// it over committed state after earlier overlays, until authoritative publication. Stages
    /// joining an identical pending flight, or never followed by a spawn, are discarded.
    pub fn optimistic(&mut self, transform: impl Fn(&mut S) + Send + 'static) -> &mut Self
    where
        S: Clone,
    {
        self.optimistic
            .get_or_insert_with(|| Overlay {
                task: 0,
                scope: 0,
                clone: <S as Clone>::clone,
                transforms: Vec::new(),
                work_pending: true,
                fetches: BTreeMap::new(),
            })
            .transforms
            .push(Box::new(transform));
        self
    }
    pub fn keyed(&mut self, key: impl Serialize) -> TaskBuilder<'_, S> {
        TaskBuilder {
            tasks: self,
            key: Some(encode(key)),
            rollback: None,
        }
    }
    pub fn rollback(
        &mut self,
        rollback: impl FnOnce(&mut S) + Send + 'static,
    ) -> TaskBuilder<'_, S> {
        TaskBuilder {
            tasks: self,
            key: None,
            rollback: Some(Box::new(rollback)),
        }
    }
    pub fn spawn<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        &mut self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    pub fn spawn_with<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        &mut self,
        job: impl FnOnce(TaskApp<S>) -> F + Send + 'static,
    ) -> TaskRef {
        TaskBuilder {
            tasks: self,
            key: None,
            rollback: None,
        }
        .spawn_with(job)
    }
    pub fn refetch(&mut self, query: &str, input: Value) -> TaskRef {
        let reference = self.reference(&format!("{query}.fetch"));
        self.work.push(Work::Refetch {
            reference: reference.clone(),
            query: query.into(),
            input,
        });
        reference
    }
}
impl<S: Send + 'static> TaskBuilder<'_, S> {
    pub fn rollback(mut self, rollback: impl FnOnce(&mut S) + Send + 'static) -> Self {
        self.rollback = Some(Box::new(rollback));
        self
    }
    pub fn spawn<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    /// Keyed spawns join a pending flight with the identical command input. Changed input
    /// becomes a new task queued behind the pending predecessor; its overlay stacks in issue order.
    /// An identical intent reissued after failure reuses the idempotency key; anything
    /// else gets a fresh one.
    pub fn spawn_with<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        self,
        job: impl FnOnce(TaskApp<S>) -> F + Send + 'static,
    ) -> TaskRef {
        let key = self.key.as_ref().map(canonical);
        if let Some((latest, status)) = key.as_ref().and_then(|key| self.tasks.intents.get(key)) {
            if status == "pending" && latest.input == self.tasks.input {
                let reference = TaskRef {
                    id: latest.task,
                    name: self.tasks.command.clone(),
                };
                // The pending flight's overlay already shows this intent; undo only the
                // duplicate invocation's committed apply.
                self.tasks.optimistic = None;
                self.tasks.work.push(Work::Duplicate(self.rollback));
                return reference;
            }
        }
        let reference = self.tasks.reference(&self.tasks.command.clone());
        let overlay = self.tasks.optimistic.take();
        let mut flight = Flight::default();
        let mut intent = None;
        if let Some(key) = key {
            let latest = self.tasks.intents.get(&key);
            let idempotency_key = match latest {
                Some((latest, status))
                    if status == "failed" && latest.input == self.tasks.input =>
                {
                    latest.idempotency_key.clone()
                }
                _ => fresh_idempotency_key(),
            };
            flight = Flight {
                after: latest
                    .filter(|(_, status)| status == "pending")
                    .map(|(latest, _)| latest.task),
                idempotency_key: Some(idempotency_key.clone()),
                scope: Some(latest.map_or(reference.id, |(latest, _)| latest.scope)),
            };
            let issued = Intent {
                input: self.tasks.input.clone(),
                idempotency_key,
                task: reference.id,
                scope: flight.scope.expect("keyed scope"),
            };
            self.tasks
                .intents
                .insert(key.clone(), (issued.clone(), "pending".into()));
            intent = Some((key, issued));
        }
        self.tasks.work.push(Work::Job {
            reference: reference.clone(),
            key: self.key,
            rollback: self.rollback,
            overlay,
            intent,
            flight,
            job: Box::new(move |app| {
                Fetch::new(async move { job(app).await.map(encode).map_err(Error::from_tagged) })
            }),
        });
        reference
    }
}
pub struct TaskApp<S> {
    control: Control<S>,
    command: String,
    root: u64,
    idempotency_key: Option<String>,
    owner: u64,
}
impl<S> Clone for TaskApp<S> {
    fn clone(&self) -> Self {
        Self {
            control: self.control.clone(),
            command: self.command.clone(),
            root: self.root,
            idempotency_key: self.idempotency_key.clone(),
            owner: self.owner,
        }
    }
}
impl<S> TaskApp<S> {
    /// Stable across an identical intent reissued after failure; always set for keyed tasks.
    pub fn idempotency_key(&self) -> Option<&str> {
        self.idempotency_key.as_deref()
    }
}
impl<S: Send + 'static> TaskApp<S> {
    /// Publishes authoritative state and acknowledges this task's optimistic overlay.
    pub async fn commit<R>(&self, change: impl FnOnce(&mut S) -> R + Send) -> R {
        self.write_inner(change, true)
    }
    /// Independent progress or bookkeeping write; does not acknowledge the overlay.
    pub async fn write<R>(&self, change: impl FnOnce(&mut S) -> R + Send) -> R {
        self.write_inner(change, false)
    }
    fn write_inner<R>(&self, change: impl FnOnce(&mut S) -> R + Send, acknowledge: bool) -> R {
        let mut g = self.control.shared.lock();
        if g.closed {
            drop(g);
            panic!("application is shut down");
        }
        let result = change(&mut g.state);
        if acknowledge {
            g.release_overlays(Some((self.owner, self.root)), None, None);
        }
        g.revision += 1;
        self.control.shared.publish(&g);
        result
    }
    /// Child work is registered before launch, so idle includes the whole task tree.
    pub fn spawn<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        &self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    pub fn spawn_with<
        O: Serialize + Send + 'static,
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<O, E>> + Send + 'static,
    >(
        &self,
        job: impl FnOnce(TaskApp<S>) -> F + Send + 'static,
    ) -> TaskRef {
        let mut g = self.control.shared.lock();
        g.next_task += 1;
        let reference = TaskRef {
            id: g.next_task,
            name: self.command.clone(),
        };
        Control::record(
            &mut g,
            &reference,
            None,
            None,
            Some((self.root, self.owner)),
        );
        if g.closed {
            let error = Error::new("TaskFailed", "application is shut down");
            let task = g.tasks.last_mut().expect("recorded child task");
            task.status = "failed".into();
            task.error = Some(error);
            g.settled(reference.id, None);
            g.revision += 1;
            self.control.shared.publish(&g);
            return reference;
        }
        self.control.shared.publish(&g);
        drop(g);
        self.control.launch(
            reference.clone(),
            Box::new(move |app| {
                Fetch::new(async move { job(app).await.map(encode).map_err(Error::from_tagged) })
            }),
            Flight::default(),
        );
        reference
    }
    /// Registers a child fetch before launch. Its cache outcome and the last overlay
    /// release are atomic, independently of the already-settled command TaskRef.
    pub fn refetch(&self, query: &str, input: Value) -> Result<TaskRef> {
        let mut g = self.control.shared.lock();
        if g.closed {
            return Err(Error::new(
                "InstanceDisconnected",
                "application is shut down",
            ));
        }
        g.next_task += 1;
        let reference = TaskRef {
            id: g.next_task,
            name: format!("{query}.fetch"),
        };
        let job = self.control.prepare_fetch(
            &mut g,
            query,
            input.clone(),
            reference.clone(),
            Some(self.root),
        )?;
        Control::record(
            &mut g,
            &reference,
            None,
            Some(input),
            Some((self.root, self.owner)),
        );
        g.revision += 1;
        self.control.shared.publish(&g);
        drop(g);
        self.control
            .launch(reference.clone(), job, Flight::default());
        Ok(reference)
    }
}
impl<S: Send + 'static> Control<S> {
    /// Application teardown, distinct from pausing developer transport. Pending work
    /// fails in reverse issue order; no later task commit or poll can mutate state.
    pub fn shutdown(&self) {
        let mut g = self.shared.lock();
        if g.closed {
            return;
        }
        g.closed = true;
        for worker in std::mem::take(&mut g.workers).into_values() {
            worker.abort();
        }
        for poll in g.polls.drain(..) {
            poll.abort();
        }
        for index in (0..g.tasks.len()).rev() {
            if g.tasks[index].status != "pending" {
                continue;
            }
            let id = g.tasks[index].id;
            if let Some(rollback) = g.rollbacks.remove(&id) {
                rollback(&mut g.state);
            }
            let error = Error::new("TaskFailed", "application is shut down");
            let params = json!({"name":g.tasks[index].name});
            g.log("app.task", &params, Some(&error));
            g.tasks[index].status = "failed".into();
            g.tasks[index].error = Some(error);
            if g.settled_tasks.len() == 100 {
                g.settled_tasks.pop_front();
            }
            g.settled_tasks.push_back(id);
            g.notify_outcome(id);
        }
        let Inner {
            tasks,
            settled_tasks,
            ..
        } = &mut *g;
        tasks.retain(|task| task.latest || settled_tasks.contains(&task.id));
        g.overlays.clear();
        for cache in g.cache.values_mut() {
            if cache.value["_tag"] == "Loading" {
                let error = Error::new("TaskFailed", "application is shut down");
                cache.value = match &cache.previous {
                    Some(value) => {
                        json!({"_tag":"Failure","stale":true,"value":value,"error":error})
                    }
                    None => json!({"_tag":"Failure","stale":false,"error":error}),
                };
            }
        }
        g.revision += 1;
        self.shared.publish(&g);
    }
    pub fn watch<T: DeserializeOwned>(&self) -> Watch<T> {
        Watch {
            rx: self.shared.frames.subscribe(),
            marker: PhantomData,
        }
    }
    /// Latest outcome for one command/key, from the same revision as other queries.
    pub fn task(&self, command: &str, key: impl Serialize) -> QueryReceipt<Option<Task>> {
        let key = encode(key);
        let g = self.shared.lock();
        QueryReceipt {
            value: g
                .tasks
                .iter()
                .rev()
                .find(|t| t.parent.is_none() && t.name == command && t.key.as_ref() == Some(&key))
                .cloned(),
            revision: g.revision,
        }
    }
    pub async fn snapshot(&self) -> Result<Value> {
        Ok(self.shared.frames.borrow().clone())
    }
    fn prepare_fetch(
        &self,
        g: &mut Inner<S>,
        name: &str,
        input: Value,
        reference: TaskRef,
        root: Option<u64>,
    ) -> Result<Job<S>> {
        let op = g
            .ops
            .get(name)
            .ok_or_else(|| Error::new("UnknownOp", name))?;
        op.validator
            .validate(&input)
            .map_err(|e| invalid(e.to_string()))?;
        if g.closed {
            return Err(Error::new(
                "InstanceDisconnected",
                "application is shut down",
            ));
        }
        let Handler::Async(load) = &op.handler else {
            return Err(Error::new("UnknownOp", name));
        };
        let key = format!("{name}:{}", canonical(&input));
        let fetch = load(&*g.view(), input, &self.task_observer())?;
        let previous = g.cache.get(&key).and_then(|c| c.previous.clone());
        let mut value = match &previous {
            Some(value) => json!({"_tag":"Loading","stale":true,"value":value}),
            None => json!({"_tag":"Loading","stale":false}),
        };
        if let Some(error) = g.cache.get(&key).and_then(|cache| cache.value.get("error")) {
            value["error"] = error.clone();
        }
        let id = reference.id;
        let cache = g.cache.entry(key.clone()).or_insert_with(|| Cache {
            value: Value::Null,
            previous: None,
            generation: id,
            pending_epoch: None,
            staged: VecDeque::new(),
        });
        // Only still-pending work shares an epoch. Staged truth is immutable.
        let epoch = cache.pending_epoch.unwrap_or(id);
        cache.value = value;
        cache.generation = id;
        cache.pending_epoch = Some(epoch);
        if let Some(overlay) =
            root.and_then(|root| g.overlays.iter_mut().find(|overlay| overlay.task == root))
        {
            let epochs = overlay.fetches.entry(key.clone()).or_default();
            if epochs.last() != Some(&epoch) {
                epochs.push(epoch);
            }
        }
        let query = name.to_owned();
        Ok(Box::new(move |app| {
            Fetch::new(async move {
                let result = std::panic::AssertUnwindSafe(fetch)
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err(Error::new("TaskFailed", "tracked fetch panicked")));
                let mut g = app.control.shared.lock();
                if g.closed {
                    return Err(Error::new("TaskFailed", "application is shut down"));
                }
                let result = result.map_err(|error| g.operation_error(&query, error));
                let outcome = result.as_ref().map(|_| ()).map_err(Clone::clone);
                let task_result = result.as_ref().ok().cloned();
                // Superseded pending work settles without changing its epoch.
                if let Some(cache) = g.cache.get_mut(&key).filter(|cache| cache.generation == id) {
                    cache.pending_epoch = None;
                    cache.staged.push_back(Publication { epoch, result });
                }
                g.log(
                    "app.task",
                    &json!({"name":reference.name}),
                    outcome.as_ref().err(),
                );
                if let Some(task) = g.tasks.iter_mut().find(|task| task.id == id) {
                    task.status = if outcome.is_ok() { "done" } else { "failed" }.into();
                    task.error = outcome.as_ref().err().cloned();
                    task.result = task_result;
                }
                g.settled(id, Some(&key));
                g.revision += 1;
                app.control.shared.publish(&g);
                outcome.map(|_| Value::Null)
            })
        }))
    }
    fn is_pending(&self, id: u64) -> bool {
        self.shared
            .lock()
            .tasks
            .iter()
            .any(|task| task.id == id && task.status == "pending")
    }
    /// Runs one recorded task after its predecessor settles. The command outcome
    /// does not wait for child fetches; their last settlement releases its overlay.
    fn launch(&self, reference: TaskRef, job: Job<S>, flight: Flight) {
        let control = self.clone();
        let id = reference.id;
        let worker = tokio::spawn(async move {
            let (owner, root) = {
                let g = control.shared.lock();
                if g.closed {
                    return;
                }
                let task = g
                    .tasks
                    .iter()
                    .find(|task| task.id == reference.id)
                    .expect("recorded task");
                (task.owner, task.parent.unwrap_or(task.id))
            };
            if let Some(after) = flight.after {
                let mut events = control.shared.events.subscribe();
                while control.is_pending(after) {
                    if events.changed().await.is_err() {
                        break;
                    }
                }
            }
            let app = TaskApp {
                control: control.clone(),
                command: reference.name.clone(),
                root,
                owner,
                idempotency_key: flight.idempotency_key,
            };
            let outcome = std::panic::AssertUnwindSafe(async move { job(app).await })
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(Error::new("TaskFailed", "tracked task panicked")));
            let mut g = control.shared.lock();
            g.workers.remove(&reference.id);
            if let Some(index) = g
                .tasks
                .iter()
                .position(|task| task.id == reference.id && task.status == "pending")
            {
                let outcome = outcome.map_err(|error| g.operation_error(&reference.name, error));
                let rollback = g.rollbacks.remove(&reference.id);
                if let (Err(_), Some(rollback)) = (&outcome, rollback) {
                    // Rollback commits before the failure is published.
                    rollback(&mut g.state);
                }
                g.log(
                    "app.task",
                    &json!({"name":reference.name}),
                    outcome.as_ref().err(),
                );
                let task = &mut g.tasks[index];
                task.status = if outcome.is_ok() { "done" } else { "failed" }.into();
                match outcome {
                    Ok(value) => task.result = Some(value),
                    Err(error) => task.error = Some(error),
                }
                g.settled(reference.id, None);
                g.revision += 1;
                control.shared.publish(&g);
            }
        });
        let abort = worker.abort_handle();
        let mut g = self.shared.lock();
        if !g.closed
            && g.tasks
                .iter()
                .any(|task| task.id == id && task.status == "pending")
        {
            g.workers.insert(id, abort);
        } else {
            abort.abort();
        }
    }
    fn record(
        g: &mut Inner<S>,
        reference: &TaskRef,
        key: Option<Value>,
        input: Option<Value>,
        parent: Option<(u64, u64)>,
    ) {
        if parent.is_none() {
            if let Some(index) = g
                .tasks
                .iter()
                .position(|task| task.latest && task.name == reference.name && task.key == key)
            {
                g.tasks[index].latest = false;
                if g.tasks[index].status != "pending"
                    && !g.settled_tasks.contains(&g.tasks[index].id)
                {
                    g.tasks.remove(index);
                }
            }
        }
        g.tasks.push(Task {
            id: reference.id,
            name: reference.name.clone(),
            key,
            input,
            status: "pending".into(),
            error: None,
            result: None,
            parent: parent.map(|(id, _)| id),
            owner: parent.map_or(reference.id, |(_, owner)| owner),
            latest: parent.is_none(),
        });
    }
    fn query(&self, name: &str, input: Value) -> Result<Value> {
        if name == "tasks" {
            if input != json!({}) {
                return Err(invalid("tasks takes no input"));
            }
            let g = self.shared.lock();
            return Ok(json!({"value":g.latest_tasks(),"revision":g.revision}));
        }
        let mut g = self.shared.lock();
        let op = g
            .ops
            .get(name)
            .ok_or_else(|| Error::new("UnknownOp", name))?;
        op.validator
            .validate(&input)
            .map_err(|e| invalid(e.to_string()))?;
        match &op.handler {
            Handler::Query(f) => Ok(
                json!({"value":f(&*g.view(),input).map_err(|error| g.operation_error(name, error))?,"revision":g.revision}),
            ),
            Handler::Command(_) => Err(Error::new("UnknownOp", name)),
            Handler::Async(_) => {
                let key = format!("{name}:{}", canonical(&input));
                if !g.cache.contains_key(&key) {
                    g.next_task += 1;
                    let reference = TaskRef {
                        id: g.next_task,
                        name: format!("{name}.fetch"),
                    };
                    let job =
                        self.prepare_fetch(&mut g, name, input.clone(), reference.clone(), None)?;
                    Self::record(&mut g, &reference, None, Some(input), None);
                    let receipt = json!({"value":g.cache[&key].value,"revision":g.revision});
                    self.shared.publish(&g);
                    drop(g);
                    self.launch(reference, job, Flight::default());
                    return Ok(receipt);
                }
                Ok(json!({"value":g.cache[&key].value,"revision":g.revision}))
            }
            Handler::Projected { sources, .. } => {
                // Validate every original input before registering any source work.
                for source in sources.iter() {
                    g.ops[source]
                        .validator
                        .validate(&input)
                        .map_err(|e| invalid(e.to_string()))?;
                }
                let sources = sources.clone();
                let canonical_input = canonical(&input);
                let keys: Vec<_> = sources
                    .iter()
                    .map(|source| format!("{source}:{canonical_input}"))
                    .collect();
                let mut launch = Vec::new();
                for (source, key) in sources.iter().zip(&keys) {
                    if !g.cache.contains_key(key) {
                        g.next_task += 1;
                        let reference = TaskRef {
                            id: g.next_task,
                            name: format!("{source}.fetch"),
                        };
                        let job = match self.prepare_fetch(
                            &mut g,
                            source,
                            input.clone(),
                            reference.clone(),
                            None,
                        ) {
                            Ok(job) => job,
                            Err(error) => {
                                drop(g);
                                for (reference, job) in launch {
                                    self.launch(reference, job, Flight::default());
                                }
                                return Err(error);
                            }
                        };
                        Self::record(&mut g, &reference, None, Some(input.clone()), None);
                        launch.push((reference, job));
                    }
                }
                // The sources, local overlay, selector and revision are read under one lock.
                let receipt = g
                    .value(name, input)
                    .map(|value| json!({"value":value,"revision":g.revision}));
                if !launch.is_empty() {
                    self.shared.publish(&g);
                }
                drop(g);
                for (reference, job) in launch {
                    self.launch(reference, job, Flight::default());
                }
                receipt
            }
        }
    }
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let result = self.dispatch(method, &params).await;
        self.shared
            .lock()
            .log(method, &params, result.as_ref().err());
        result
    }
    fn prepare_selections(&self, names: &[QuerySelection]) -> Result<()> {
        self.shared.lock().names(names)?;
        for selection in names {
            let needs_fetch = {
                let g = self.shared.lock();
                match g.ops.get(selection.name()).map(|op| &op.handler) {
                    Some(Handler::Async(_)) => !g.cache.contains_key(&format!(
                        "{}:{}",
                        selection.name(),
                        canonical(&selection.input())
                    )),
                    Some(Handler::Projected { sources, .. }) => sources.iter().any(|source| {
                        !g.cache
                            .contains_key(&format!("{source}:{}", canonical(&selection.input())))
                    }),
                    _ => false,
                }
            };
            if needs_fetch {
                self.query(selection.name(), selection.input())?;
            }
        }
        Ok(())
    }
    async fn dispatch(&self, method: &str, p: &Value) -> Result<Value> {
        if !p.is_object() {
            return Err(invalid("params must be an object"));
        }
        let input = p.get("input").cloned().unwrap_or(json!({}));
        match method {
            "app.describe" => Ok(self.shared.lock().description.clone()),
            "app.query" => self.query(required(p, "name")?, input),
            "app.snapshot" => {
                let Some(selections) = p.get("queries") else {
                    return self.snapshot().await;
                };
                let names: Vec<QuerySelection> = decode(selections.clone())?;
                self.prepare_selections(&names)?;
                let g = self.shared.lock();
                Ok(json!({"revision":g.revision,"queries":g.projections(&names)?}))
            }
            "app.invoke" => {
                let names: Vec<QuerySelection> =
                    decode(p.get("returnQueries").cloned().unwrap_or(json!([])))?;
                let name = required(p, "name")?;
                self.prepare_selections(&names)?;
                let mut g = self.shared.lock();
                g.names(&names)?;
                if g.closed {
                    return Err(Error::new(
                        "InstanceDisconnected",
                        "application is shut down",
                    ));
                }
                let op = g
                    .ops
                    .get(name)
                    .ok_or_else(|| Error::new("UnknownOp", name))?;
                op.validator
                    .validate(&input)
                    .map_err(|e| invalid(e.to_string()))?;
                let intents = g
                    .intents
                    .iter()
                    .filter(|((command, _), _)| command == name)
                    .map(|((_, key), intent)| {
                        let status = g
                            .tasks
                            .iter()
                            .find(|task| task.id == intent.task)
                            .map_or_else(|| "done".into(), |task| task.status.clone());
                        (key.clone(), (intent.clone(), status))
                    })
                    .collect();
                let mut tasks = Tasks {
                    next: g.next_task,
                    command: name.into(),
                    input: canonical(&input),
                    intents,
                    optimistic: None,
                    work: vec![],
                };
                let Inner { state, ops, .. } = &mut *g;
                let result = match &ops[name].handler {
                    Handler::Command(f) => f(state, input, &mut tasks),
                    _ => return Err(Error::new("UnknownOp", name)),
                }
                .map_err(|error| g.operation_error(name, error))?;
                g.next_task = tasks.next;
                let mut launch = vec![];
                for work in tasks.work {
                    match work {
                        Work::Duplicate(rollback) => {
                            if let Some(rollback) = rollback {
                                rollback(&mut g.state);
                            }
                        }
                        Work::Job {
                            reference,
                            key,
                            rollback,
                            overlay,
                            intent,
                            flight,
                            job,
                        } => {
                            Self::record(&mut g, &reference, key, None, None);
                            let scope = flight.scope.unwrap_or(reference.id);
                            g.tasks.last_mut().expect("recorded root task").owner = scope;
                            if let Some(rollback) = rollback {
                                g.rollbacks.insert(reference.id, rollback);
                            }
                            if let Some(mut overlay) = overlay {
                                overlay.task = reference.id;
                                overlay.scope = scope;
                                g.overlays.push(overlay);
                            }
                            if let Some((key, intent)) = intent {
                                g.intents.insert((name.to_owned(), key), intent);
                            }
                            launch.push((reference, job, flight));
                        }
                        Work::Refetch {
                            reference,
                            query,
                            input,
                        } => {
                            // Invalid internal refetch is a failed tracked task, not a lost command commit.
                            let job: Job<S> = match self.prepare_fetch(
                                &mut g,
                                &query,
                                input.clone(),
                                reference.clone(),
                                None,
                            ) {
                                Ok(job) => job,
                                Err(e) => Box::new(move |_| Fetch::new(async move { Err(e) })),
                            };
                            Self::record(&mut g, &reference, None, Some(input), None);
                            launch.push((reference, job, Flight::default()));
                        }
                    }
                }
                g.revision += 1;
                self.shared.publish(&g);
                let mut receipt = json!({"result":result,"revision":g.revision});
                if p.get("returnQueries").is_some() {
                    receipt["queries"] = g.projections(&names)?;
                }
                drop(g);
                for (reference, job, flight) in launch {
                    self.launch(reference, job, flight);
                }
                Ok(receipt)
            }
            "app.tasks" => {
                let g = self.shared.lock();
                Ok(json!({"value":g.tasks,"revision":g.revision}))
            }
            "app.logs" => {
                let since = match p.get("since") {
                    Some(v) => v
                        .as_u64()
                        .ok_or_else(|| invalid("since must be nonnegative integer"))?,
                    None => 0,
                };
                Ok(encode(
                    self.shared
                        .lock()
                        .logs
                        .iter()
                        .filter(|v| v["sequence"].as_u64().unwrap_or(0) > since)
                        .cloned()
                        .collect::<Vec<_>>(),
                ))
            }
            "app.idle" | "app.wait" => {
                let ms = p
                    .get("timeoutMs")
                    .cloned()
                    .unwrap_or(json!(5000))
                    .as_u64()
                    .filter(|v| *v <= 300000)
                    .ok_or_else(|| invalid("timeoutMs outside 0..300000"))?;
                let names: Vec<QuerySelection> =
                    decode(p.get("returnQueries").cloned().unwrap_or(json!([])))?;
                let mut events = self.shared.events.subscribe();
                let predicate = if method == "app.wait" {
                    let pred = Predicate::parse(
                        p.get("predicate")
                            .ok_or_else(|| invalid("predicate required"))?,
                    )?;
                    self.query(required(p, "query")?, input.clone())?;
                    Some(pred)
                } else {
                    self.prepare_selections(&names)?;
                    None
                };
                let work = async {
                    loop {
                        if let Some(pred) = &predicate {
                            let q = self.query(required(p, "query")?, input.clone())?;
                            if pred.matches(&q["value"]) {
                                return Ok(q);
                            }
                        } else {
                            let g = self.shared.lock();
                            if !g.tasks.iter().any(|t| t.status == "pending") {
                                return Ok(
                                    json!({"revision":g.revision,"tasks":g.tasks,"queries":g.projections(&names)?}),
                                );
                            }
                        }
                        events.changed().await.map_err(|_| {
                            Error::new("InstanceDisconnected", "event source closed")
                        })?;
                    }
                };
                tokio::time::timeout(Duration::from_millis(ms), work)
                    .await
                    .unwrap_or_else(|_| {
                        Err(Error::new(
                            if method == "app.idle" {
                                "NotIdle"
                            } else {
                                "Timeout"
                            },
                            "deadline expired",
                        ))
                    })
            }
            "app.screenshot" => Err(Error::new("CapabilityUnavailable", "no screenshot adapter")),
            "app.subscribe" | "app.unsubscribe" => {
                Err(invalid("subscriptions require the owned broker transport"))
            }
            _ => Err(Error::new("MethodNotFound", method)),
        }
    }
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{key} must be a string")))
}
struct Predicate {
    pointer: String,
    op: String,
    value: Value,
}
impl Predicate {
    fn parse(v: &Value) -> Result<Self> {
        let pointer = required(v, "pointer")?.to_owned();
        let op = required(v, "op")?.to_owned();
        if !pointer.is_empty() && !pointer.starts_with('/') {
            return Err(invalid("invalid JSON pointer"));
        }
        let bytes = pointer.as_bytes();
        for (i, b) in bytes.iter().enumerate() {
            if *b == b'~' && !matches!(bytes.get(i + 1), Some(b'0' | b'1')) {
                return Err(invalid("invalid pointer escape"));
            }
        }
        if !["equals", "gte", "lte", "contains", "exists"].contains(&op.as_str()) {
            return Err(invalid("unknown predicate operator"));
        }
        let value = v.get("value").cloned().unwrap_or(json!(true));
        if op != "exists" && v.get("value").is_none() {
            return Err(invalid("predicate value required"));
        }
        if ["gte", "lte"].contains(&op.as_str()) && !value.is_number() {
            return Err(invalid("numeric predicate requires number"));
        }
        if op == "exists" && !value.is_boolean() {
            return Err(invalid("exists requires boolean"));
        }
        Ok(Self { pointer, op, value })
    }
    fn matches(&self, v: &Value) -> bool {
        let at = v.pointer(&self.pointer);
        match self.op.as_str() {
            "exists" => at.is_some() == self.value.as_bool().unwrap_or(true),
            "equals" => at == Some(&self.value),
            "gte" => at
                .and_then(Value::as_f64)
                .zip(self.value.as_f64())
                .is_some_and(|(a, b)| a >= b),
            "lte" => at
                .and_then(Value::as_f64)
                .zip(self.value.as_f64())
                .is_some_and(|(a, b)| a <= b),
            "contains" => at.is_some_and(|a| match a {
                Value::Array(a) => a.contains(&self.value),
                Value::String(s) => self.value.as_str().is_some_and(|v| s.contains(v)),
                _ => false,
            }),
            _ => false,
        }
    }
}

/// Explicit owner configuration; tokens are never included in describe metadata.
pub struct DevConfig {
    pub port: u16,
    pub token: String,
    pub instance: Option<String>,
    pub ui_attach: Option<Value>,
}
