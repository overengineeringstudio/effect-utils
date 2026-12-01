#![forbid(unsafe_code)]
//! Typed application control. Commands publish one atomic projection frame; futures run outside transactions.
//!
//! Ops-only `#[app]` implementations infer queries from `&self`, commands from
//! `&mut self`, and asynchronous queries from `Fetch<T, E>`. Tasks inherit the
//! command name; `tasks.keyed(key).rollback(change).spawn(future)` shares pending
//! work and commits rollback before publishing failure. Use `spawn_with` when
//! work needs a `TaskApp` for commits or child tasks. Snapshot frames always carry
//! `{name,input,value}` arrays under one revision, including the built-in `tasks`
//! query (latest outcome per command/key). Native hosts own enable and polling
//! lifetimes through `host::run_with`; dropping the session cancels its schedules.
pub use app_control_macros::app;
use futures_util::FutureExt;
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
pub use {schemars, serde, serde_json};

mod transport;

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
        let tag = data
            .get("_tag")
            .or_else(|| data.get("tag"))
            .and_then(Value::as_str)
            .unwrap_or("Error")
            .to_owned();
        Self {
            tag,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
    #[serde(skip)]
    parent: Option<u64>,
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
enum QuerySelection {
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

/// Closed wire states; stale variants carry an earlier success, including retry errors.
#[derive(Debug, Clone, PartialEq)]
pub enum AsyncValue<T> {
    Loading,
    LoadingError(Error),
    LoadingStale(T),
    LoadingStaleError(T, Error),
    Success(T),
    Failure(Error),
    FailureStale(T, Error),
}
impl<T: Serialize> Serialize for AsyncValue<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let v = match self {
            Self::Loading => json!({"_tag":"Loading","stale":false}),
            Self::LoadingError(error) => json!({"_tag":"Loading","stale":false,"error":error}),
            Self::LoadingStale(v) => json!({"_tag":"Loading","stale":true,"value":v}),
            Self::LoadingStaleError(v, e) => {
                json!({"_tag":"Loading","stale":true,"value":v,"error":e})
            }
            Self::Success(v) => json!({"_tag":"Success","stale":false,"value":v}),
            Self::Failure(e) => json!({"_tag":"Failure","stale":false,"error":e}),
            Self::FailureStale(v, e) => json!({"_tag":"Failure","stale":true,"value":v,"error":e}),
        };
        v.serialize(s)
    }
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for AsyncValue<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let mut v = Value::deserialize(d)?;
        let o = v
            .as_object_mut()
            .ok_or_else(|| serde::de::Error::custom("AsyncValue must be an object"))?;
        let tag = o.remove("_tag");
        let stale = o.remove("stale");
        let value = o.remove("value");
        let error = o.remove("error");
        let parse = |v| serde_json::from_value(v).map_err(serde::de::Error::custom);
        if !o.is_empty() {
            return Err(serde::de::Error::custom("unknown AsyncValue field"));
        }
        match (
            tag.as_ref().and_then(Value::as_str),
            stale.and_then(|s| s.as_bool()),
            value,
            error,
        ) {
            (Some("Loading"), Some(false), None, None) => Ok(Self::Loading),
            (Some("Loading"), Some(false), None, Some(error)) => Ok(Self::LoadingError(
                serde_json::from_value(error).map_err(serde::de::Error::custom)?,
            )),
            (Some("Loading"), Some(true), Some(v), None) => Ok(Self::LoadingStale(parse(v)?)),
            (Some("Loading"), Some(true), Some(v), Some(e)) => Ok(Self::LoadingStaleError(
                parse(v)?,
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            (Some("Success"), Some(false), Some(v), None) => Ok(Self::Success(parse(v)?)),
            (Some("Failure"), Some(false), None, Some(e)) => Ok(Self::Failure(
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            (Some("Failure"), Some(true), Some(v), Some(e)) => Ok(Self::FailureStale(
                parse(v)?,
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            _ => Err(serde::de::Error::custom("invalid AsyncValue state")),
        }
    }
}
impl<T: JsonSchema> JsonSchema for AsyncValue<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        format!("AsyncValue_{}", T::schema_name()).into()
    }
    fn json_schema(g: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let value = g.subschema_for::<T>();
        let error = g.subschema_for::<Error>();
        let states = [("Loading",false,false,false),("Loading",false,false,true),("Loading",true,true,false),("Loading",true,true,true),("Success",false,true,false),("Failure",false,false,true),("Failure",true,true,true)].into_iter().map(|(tag,stale,has_value,has_error)| {
            let mut props = json!({"_tag":{"const":tag},"stale":{"const":stale}}); let mut required = vec!["_tag","stale"];
            if has_value { props["value"]=encode(&value); required.push("value"); } if has_error { props["error"]=encode(&error); required.push("error"); }
            json!({"type":"object","additionalProperties":false,"properties":props,"required":required})
        }).collect::<Vec<_>>();
        serde_json::from_value(json!({"oneOf":states})).expect("valid schema")
    }
}

type Query<S> = Box<dyn Fn(&S, Value) -> Result<Value> + Send + Sync>;
type Command<S> = Box<dyn Fn(&mut S, Value, &mut Tasks<S>) -> Result<Value> + Send + Sync>;
type Loader<S> = Box<dyn Fn(&S, Value) -> Result<Fetch<Value>> + Send + Sync>;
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
    handler: Handler<S>,
}
pub struct App<S> {
    name: String,
    state: S,
    ops: BTreeMap<String, Op<S>>,
}
impl<S: Send + 'static> App<S> {
    pub fn new(name: &str, state: S) -> Self {
        assert!(!name.is_empty());
        Self {
            name: name.into(),
            state,
            ops: BTreeMap::new(),
        }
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
        mut self,
        name: &str,
        description: &str,
        run: impl Fn(&S, I) -> Fetch<O, E> + Send + Sync + 'static,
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
            Handler::Async(Box::new(move |s, i| {
                let fetch = run(s, decode(i)?);
                Ok(Fetch::new(async move {
                    fetch.await.map(encode).map_err(Error::from_tagged)
                }))
            })),
        );
        self.ops.get_mut(name).expect("inserted query").description["errors"] =
            encode(schema_for!(E));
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
    pub fn build(self) -> Control<S> {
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
            cache: BTreeMap::new(),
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

struct Cache {
    value: Value,
    previous: Option<Value>,
    generation: u64,
}
struct Inner<S> {
    state: S,
    ops: BTreeMap<String, Op<S>>,
    description: Value,
    revision: u64,
    tasks: Vec<Task>,
    next_task: u64,
    cache: BTreeMap<String, Cache>,
    logs: VecDeque<Value>,
    sequence: u64,
}
impl<S> Inner<S> {
    fn frame(&self) -> Value {
        let queries=self.ops.iter().filter_map(|(name,op)|match &op.handler {
            Handler::Query(f) if op.no_input=>Some(json!({"name":name,"input":{},"value":f(&self.state,json!({})).expect("no-input projection")})),_=>None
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
        if name == "tasks" {
            return Ok(encode(self.latest_tasks()));
        }
        match &self.ops[name].handler {
            Handler::Query(f) => f(&self.state, input),
            Handler::Async(_) => Ok(self
                .cache
                .get(&format!("{name}:{}", canonical(&input)))
                .map(|c| c.value.clone())
                .unwrap_or_else(|| json!({"_tag":"Loading","stale":false}))),
            Handler::Projected { sources, select } => {
                let states = sources
                    .iter()
                    .map(|n| self.value(n, input.clone()))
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
                    &self.state,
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
        names.iter().map(|s|Ok(json!({"name":s.name(),"input":s.input(),"value":self.value(s.name(),s.input())?}))).collect::<Result<Vec<_>>>().map(Value::Array)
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
}
impl<S> Shared<S> {
    fn lock(&self) -> MutexGuard<'_, Inner<S>> {
        self.inner.lock().expect("application state lock poisoned")
    }
    fn publish(&self, g: &Inner<S>) {
        self.frames.send_replace(g.frame());
        self.events.send_modify(|e| *e += 1);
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
type Job<S> = Box<dyn FnOnce(TaskApp<S>) -> Fetch<()> + Send>;
type Rollback<S> = Box<dyn FnOnce(&mut S) + Send>;
enum Work<S> {
    Job {
        reference: TaskRef,
        key: Option<Value>,
        rollback: Option<Rollback<S>>,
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
    pending: Vec<Task>,
    work: Vec<Work<S>>,
}
pub struct TaskBuilder<'a, S> {
    tasks: &'a mut Tasks<S>,
    key: Option<Value>,
    rollback: Option<Rollback<S>>,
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
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    >(
        &mut self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    pub fn spawn_with<
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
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
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    >(
        self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    pub fn spawn_with<
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    >(
        self,
        job: impl FnOnce(TaskApp<S>) -> F + Send + 'static,
    ) -> TaskRef {
        if self.key.is_some() {
            if let Some(task) = self
                .tasks
                .pending
                .iter()
                .find(|t| t.name == self.tasks.command && t.key == self.key)
            {
                let reference = TaskRef {
                    id: task.id,
                    name: task.name.clone(),
                };
                // Undo only the duplicate invocation's optimistic apply.
                self.tasks.work.push(Work::Duplicate(self.rollback));
                return reference;
            }
        }
        let reference = self.tasks.reference(&self.tasks.command.clone());
        self.tasks.pending.push(Task {
            id: reference.id,
            name: reference.name.clone(),
            key: self.key.clone(),
            status: "pending".into(),
            error: None,
            parent: None,
        });
        self.tasks.work.push(Work::Job {
            reference: reference.clone(),
            key: self.key,
            rollback: self.rollback,
            job: Box::new(move |app| {
                Fetch::new(async move { job(app).await.map_err(Error::from_tagged) })
            }),
        });
        reference
    }
}
pub struct TaskApp<S> {
    control: Control<S>,
    command: String,
    id: u64,
}
impl<S> Clone for TaskApp<S> {
    fn clone(&self) -> Self {
        Self {
            control: self.control.clone(),
            command: self.command.clone(),
            id: self.id,
        }
    }
}
impl<S: Send + 'static> TaskApp<S> {
    pub async fn commit<R>(&self, change: impl FnOnce(&mut S) -> R + Send) -> R {
        let mut g = self.control.shared.lock();
        let result = change(&mut g.state);
        g.revision += 1;
        self.control.shared.publish(&g);
        result
    }
    /// Child work is registered before launch, so idle includes the whole task tree.
    pub fn spawn<
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    >(
        &self,
        future: F,
    ) -> TaskRef {
        self.spawn_with(move |_| future)
    }
    pub fn spawn_with<
        E: Serialize + std::fmt::Display + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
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
        Control::record(&mut g, &reference);
        g.tasks.last_mut().expect("recorded child task").parent = Some(self.id);
        self.control.shared.publish(&g);
        drop(g);
        self.control.launch(
            reference.clone(),
            Box::new(move |app| {
                Fetch::new(async move { job(app).await.map_err(Error::from_tagged) })
            }),
        );
        reference
    }
}
impl<S: Send + 'static> Control<S> {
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
    ) -> Result<Job<S>> {
        let op = g
            .ops
            .get(name)
            .ok_or_else(|| Error::new("UnknownOp", name))?;
        op.validator
            .validate(&input)
            .map_err(|e| invalid(e.to_string()))?;
        let Handler::Async(load) = &op.handler else {
            return Err(Error::new("UnknownOp", name));
        };
        let fetch = load(&g.state, input.clone())?;
        let key = format!("{name}:{}", canonical(&input));
        let previous = g.cache.get(&key).and_then(|c| c.previous.clone());
        let mut value = match &previous {
            Some(value) => json!({"_tag":"Loading","stale":true,"value":value}),
            None => json!({"_tag":"Loading","stale":false}),
        };
        if let Some(error) = g.cache.get(&key).and_then(|cache| cache.value.get("error")) {
            value["error"] = error.clone();
        }
        g.cache.insert(
            key.clone(),
            Cache {
                value,
                previous,
                generation: reference.id,
            },
        );
        let id = reference.id;
        Ok(Box::new(move |app| {
            Fetch::new(async move {
                let result = std::panic::AssertUnwindSafe(fetch)
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err(Error::new("InternalError", "tracked fetch panicked")));
                let mut g = app.control.shared.lock();
                // Superseded fetches may finish but cannot overwrite a newer generation.
                if g.cache.get(&key).is_some_and(|c| c.generation == id) {
                    let c = g.cache.get_mut(&key).expect("fetch cache entry retained");
                    match &result {
                        Ok(v) => {
                            c.previous = Some(v.clone());
                            c.value = json!({"_tag":"Success","stale":false,"value":v});
                        }
                        Err(e) => {
                            c.value = match &c.previous {
                                Some(v) => {
                                    json!({"_tag":"Failure","stale":true,"value":v,"error":e})
                                }
                                None => json!({"_tag":"Failure","stale":false,"error":e}),
                            };
                        }
                    }
                }
                g.log(
                    "app.task",
                    &json!({"name":reference.name}),
                    result.as_ref().err(),
                );
                // Cache values and task outcomes form one committed frame.
                if let Some(task) = g.tasks.iter_mut().find(|task| task.id == id) {
                    task.status = if result.is_ok() { "done" } else { "failed" }.into();
                    task.error = result.as_ref().err().cloned();
                }
                g.revision += 1;
                app.control.shared.publish(&g);
                result.map(|_| ())
            })
        }))
    }
    fn launch(&self, reference: TaskRef, job: Job<S>) {
        let control = self.clone();
        tokio::spawn(async move {
            let app = TaskApp {
                control: control.clone(),
                command: reference.name.clone(),
                id: reference.id,
            };
            let outcome = std::panic::AssertUnwindSafe(async move { job(app).await })
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(Error::new("InternalError", "tracked task panicked")));
            let mut g = control.shared.lock();
            if let Some(index) = g
                .tasks
                .iter()
                .position(|task| task.id == reference.id && task.status == "pending")
            {
                g.log(
                    "app.task",
                    &json!({"name":reference.name}),
                    outcome.as_ref().err(),
                );
                let task = &mut g.tasks[index];
                task.status = if outcome.is_ok() { "done" } else { "failed" }.into();
                task.error = outcome.err();
                g.revision += 1;
                control.shared.publish(&g);
            }
        });
    }
    fn record(g: &mut Inner<S>, reference: &TaskRef) {
        g.tasks.push(Task {
            id: reference.id,
            name: reference.name.clone(),
            key: None,
            status: "pending".into(),
            error: None,
            parent: None,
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
            Handler::Query(f) => Ok(json!({"value":f(&g.state,input)?,"revision":g.revision})),
            Handler::Command(_) => Err(Error::new("UnknownOp", name)),
            Handler::Async(_) => {
                let key = format!("{name}:{}", canonical(&input));
                if !g.cache.contains_key(&key) {
                    g.next_task += 1;
                    let reference = TaskRef {
                        id: g.next_task,
                        name: format!("{name}.fetch"),
                    };
                    let job = self.prepare_fetch(&mut g, name, input.clone(), reference.clone())?;
                    Self::record(&mut g, &reference);
                    let receipt = json!({"value":g.cache[&key].value,"revision":g.revision});
                    self.shared.publish(&g);
                    drop(g);
                    self.launch(reference, job);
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
                        ) {
                            Ok(job) => job,
                            Err(error) => {
                                drop(g);
                                for (reference, job) in launch {
                                    self.launch(reference, job);
                                }
                                return Err(error);
                            }
                        };
                        Self::record(&mut g, &reference);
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
                    self.launch(reference, job);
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
                let op = g
                    .ops
                    .get(name)
                    .ok_or_else(|| Error::new("UnknownOp", name))?;
                op.validator
                    .validate(&input)
                    .map_err(|e| invalid(e.to_string()))?;
                let mut tasks = Tasks {
                    next: g.next_task,
                    command: name.into(),
                    pending: g
                        .tasks
                        .iter()
                        .filter(|t| t.status == "pending")
                        .cloned()
                        .collect(),
                    work: vec![],
                };
                let Inner { state, ops, .. } = &mut *g;
                let result = match &ops[name].handler {
                    Handler::Command(f) => f(state, input, &mut tasks)?,
                    _ => return Err(Error::new("UnknownOp", name)),
                };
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
                            job,
                        } => {
                            Self::record(&mut g, &reference);
                            g.tasks.last_mut().expect("recorded task").key = key;
                            let task_id = reference.id;
                            let job: Job<S> = Box::new(move |app| {
                                Fetch::new(async move {
                                    let outcome = std::panic::AssertUnwindSafe(async {
                                        job(app.clone()).await
                                    })
                                    .catch_unwind()
                                    .await
                                    .unwrap_or_else(|_| {
                                        Err(Error::new("InternalError", "tracked task panicked"))
                                    });
                                    if let Err(error) = &outcome {
                                        // Keep the rollback-before-failure ordering without
                                        // letting a new same-key command enter between them.
                                        let mut state = app.control.shared.lock();
                                        if let Some(rollback) = rollback {
                                            rollback(&mut state.state);
                                            state.revision += 1;
                                            app.control.shared.publish(&state);
                                        }
                                        state.log(
                                            "app.task",
                                            &json!({"name":app.command}),
                                            Some(error),
                                        );
                                        let task = state
                                            .tasks
                                            .iter_mut()
                                            .find(|task| task.id == task_id)
                                            .expect("tracked task retained");
                                        task.status = "failed".into();
                                        task.error = Some(error.clone());
                                        state.revision += 1;
                                        app.control.shared.publish(&state);
                                    }
                                    outcome
                                })
                            });
                            launch.push((reference, job));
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
                                input,
                                reference.clone(),
                            ) {
                                Ok(job) => job,
                                Err(e) => Box::new(move |_| Fetch::new(async move { Err(e) })),
                            };
                            Self::record(&mut g, &reference);
                            launch.push((reference, job));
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
                for (reference, job) in launch {
                    self.launch(reference, job);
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

/// Dropping the owner closes its socket and all subscription/wait workers.
pub struct DevSession {
    task: tokio::task::JoinHandle<Result<()>>,
    polls: Vec<tokio::task::JoinHandle<()>>,
}
impl DevSession {
    pub async fn closed(&mut self) -> Result<()> {
        (&mut self.task)
            .await
            .map_err(|e| Error::new("InstanceDisconnected", e.to_string()))?
    }
    /// Schedules are scope-owned, not tasks. Idle only waits for work each tick starts.
    pub fn poll<S: Send + 'static>(
        &mut self,
        control: Control<S>,
        command: impl Into<String>,
        input: Value,
        every: Duration,
    ) -> Result<()> {
        if every.is_zero() {
            return Err(invalid("poll interval must be positive"));
        }
        let command = command.into();
        {
            let g = control.shared.lock();
            let op = g
                .ops
                .get(&command)
                .ok_or_else(|| Error::new("UnknownOp", &command))?;
            if !matches!(op.handler, Handler::Command(_)) {
                return Err(Error::new("UnknownOp", &command));
            }
            op.validator
                .validate(&input)
                .map_err(|e| invalid(e.to_string()))?;
        }
        self.polls.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let _ = control
                    .call("app.invoke", json!({"name":command,"input":input}))
                    .await;
            }
        }));
        Ok(())
    }
}
impl Drop for DevSession {
    fn drop(&mut self) {
        self.task.abort();
        for poll in &self.polls {
            poll.abort();
        }
    }
}

/// Scope-owned native host: publishes the initial frame, then reacts to state or shutdown.
pub mod host {
    use super::*;
    pub async fn run<S: Send + 'static>(
        app: Control<S>,
        render: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        run_with(app, |_| Ok(()), render).await
    }
    pub async fn run_with<S: Send + 'static>(
        app: Control<S>,
        configure: impl FnOnce(&mut DevSession) -> Result<()>,
        render: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let mut session = app.enable();
        configure(&mut session)?;
        run_session(app, session, render).await
    }

    async fn run_session<S: Send + 'static>(
        app: Control<S>,
        mut session: DevSession,
        mut render: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let mut frames = app.watch::<Value>();
        let mut control_open = true;
        render(frames.borrow())?;
        loop {
            tokio::select! {
                result=session.closed(),if control_open=>{
                    if let Err(error) = result {
                        eprintln!("app-control: developer control unavailable ({error}); native host remains active");
                    }
                    control_open = false;
                },
                result=tokio::signal::ctrl_c()=>return result.map_err(super::transport::transport_error),
                result=frames.changed()=>{result?;render(frames.borrow())?;}
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[derive(Serialize, Deserialize, JsonSchema)]
        struct Empty {}

        #[tokio::test]
        async fn unavailable_control_does_not_stop_native_frames() {
            let app = App::new("host", 0u64)
                .query::<Empty, u64>("count", "Count", |state, _| *state)
                .command::<Empty, ()>("increment", "Increment", |state, _, _| {
                    *state += 1;
                    Ok(())
                })
                .build();
            let session = DevSession {
                task: tokio::spawn(async {
                    Err(Error::new(
                        "CapabilityUnavailable",
                        "Developer control disabled",
                    ))
                }),
                polls: Vec::new(),
            };
            let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
            let mut runner = tokio::spawn(run_session(app.clone(), session, move |frame| {
                send.send(frame).expect("frame receiver retained");
                Ok(())
            }));
            assert_eq!(receive.recv().await.unwrap()["revision"], 0);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), &mut runner)
                    .await
                    .is_err()
            );
            app.call("app.invoke", json!({"name":"increment"}))
                .await
                .unwrap();
            let frame = tokio::time::timeout(Duration::from_secs(1), receive.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(frame["revision"], 1);
            runner.abort();
            assert!(runner.await.unwrap_err().is_cancelled());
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

impl<S: Send + 'static> Control<S> {
    /// Schema-derived types and the native Tauri adapter's typed invoking surface.
    pub async fn typescript(&self) -> Result<String> {
        let g = self.shared.lock();
        let mut out = format!(
            "// GENERATED — DO NOT EDIT. Source: app-control runtime operation schemas.\n// machineVersion: {}\nexport type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;\n",
            g.description["build"]["machineVersion"]
                .as_str()
                .expect("build identity")
        );
        for (name, op) in &g.ops {
            for (suffix, field) in [("Input", "input"), ("Receipt", "output")] {
                let schema = &op.description[field];
                out.push_str(&format!(
                    "export type {}{} = {};\n",
                    pascal(name),
                    suffix,
                    ts_schema(schema, schema, 0)?
                ));
            }
        }
        let tasks = g.description["ops"]
            .as_array()
            .expect("operation list")
            .iter()
            .find(|op| op["name"] == "tasks")
            .expect("built-in tasks query");
        for (suffix, field) in [("Input", "input"), ("Receipt", "output")] {
            let schema = &tasks[field];
            out.push_str(&format!(
                "export type Tasks{suffix} = {};\n",
                ts_schema(schema, schema, 0)?
            ));
        }
        out.push_str("export type SnapshotEntry =\n");
        for (name, op) in &g.ops {
            if !matches!(op.handler, Handler::Command(_)) {
                let ty = pascal(name);
                out.push_str(&format!(
                    "  | {{ name: {}; input: {ty}Input; value: {ty}Receipt['value'] }}\n",
                    encode(name)
                ));
            }
        }
        out.push_str("  | { name: 'tasks'; input: TasksInput; value: TasksReceipt['value'] };\nexport type AppFrame = { revision: number; queries: SnapshotEntry[] };\nexport function makeCommands(invoke: Invoke) { return {\n");
        for (name, op) in &g.ops {
            let ty = pascal(name);
            let native = snake(name);
            if op.no_input {
                out.push_str(&format!(
                    "  {}: (): Promise<{ty}Receipt> => invoke<{ty}Receipt>({}),\n",
                    encode(name),
                    encode(native)
                ));
            } else {
                out.push_str(&format!("  {}: (input: {ty}Input): Promise<{ty}Receipt> => invoke<{ty}Receipt>({}, input),\n",encode(name),encode(native)));
            }
        }
        out.push_str(
            "  appSnapshot: (): Promise<AppFrame> => invoke<AppFrame>('app_snapshot'),\n}; }\n",
        );
        Ok(out)
    }
}
fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}
fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() {
            if !out.is_empty() {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
fn ts_schema(s: &Value, root: &Value, depth: usize) -> Result<String> {
    if depth > 64 {
        return Err(Error::new(
            "InvalidInput",
            "recursive schema cannot be emitted as an inline TypeScript type",
        ));
    }
    if s == &json!(true) {
        return Ok("unknown".into());
    }
    if s == &json!(false) {
        return Ok("never".into());
    }
    if let Some(r) = s["$ref"].as_str() {
        let target = root
            .pointer(
                r.strip_prefix('#')
                    .ok_or_else(|| invalid("external schema references are not supported"))?,
            )
            .ok_or_else(|| invalid("unresolved schema reference"))?;
        return ts_schema(target, root, depth + 1);
    }
    if let Some(v) = s.get("const") {
        return Ok(v.to_string());
    }
    if let Some(a) = s["enum"].as_array() {
        return Ok(a
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | "));
    }
    for (field, join) in [("oneOf", " | "), ("anyOf", " | "), ("allOf", " & ")] {
        if let Some(a) = s[field].as_array() {
            return Ok(format!(
                "({})",
                a.iter()
                    .map(|v| ts_schema(v, root, depth + 1))
                    .collect::<Result<Vec<_>>>()?
                    .join(join)
            ));
        }
    }
    if let Some(types) = s["type"].as_array() {
        return Ok(types
            .iter()
            .map(|t| {
                let mut branch = s.clone();
                branch["type"] = t.clone();
                ts_schema(&branch, root, depth + 1)
            })
            .collect::<Result<Vec<_>>>()?
            .join(" | "));
    }
    Ok(match s["type"].as_str() {
        Some("null") => "null".into(),
        Some("boolean") => "boolean".into(),
        Some("integer" | "number") => "number".into(),
        Some("string") => "string".into(),
        Some("array") => {
            if let Some(items) = s["prefixItems"].as_array() {
                format!(
                    "[{}]",
                    items
                        .iter()
                        .map(|v| ts_schema(v, root, depth + 1))
                        .collect::<Result<Vec<_>>>()?
                        .join(", ")
                )
            } else {
                format!("Array<{}>", ts_schema(&s["items"], root, depth + 1)?)
            }
        }
        Some("object") => {
            let mut fields = Vec::new();
            if let Some(props) = s["properties"].as_object() {
                for (name, value) in props {
                    let required = s["required"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!(name)));
                    fields.push(format!(
                        "{}{}: {}",
                        encode(name),
                        if required { "" } else { "?" },
                        ts_schema(value, root, depth + 1)?
                    ));
                }
            }
            let object = format!("{{ {} }}", fields.join("; "));
            if s["additionalProperties"].is_object() {
                format!(
                    "{object} & Record<string, {}>",
                    ts_schema(&s["additionalProperties"], root, depth + 1)?
                )
            } else {
                object
            }
        }
        _ => "unknown".into(),
    })
}
