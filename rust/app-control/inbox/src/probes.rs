use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    future::Future,
    num::NonZeroU64,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;

#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Save,
    Fetch,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    pub values: BTreeMap<String, Vec<String>>,
    pub attempts: Vec<Attempt>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Attempt {
    pub key: String,
    pub value: String,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Release {
    pub channel: Channel,
    pub key: String,
    pub call: NonZeroU64,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerValue {
    pub key: String,
    pub values: Vec<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub status: Status,
}

#[derive(JsonSchema)]
pub enum NoErrors {}

#[derive(Default)]
struct Gate {
    calls: u64,
    outcomes: BTreeMap<NonZeroU64, bool>,
    waiters: BTreeMap<NonZeroU64, oneshot::Sender<bool>>,
}

#[derive(Default)]
pub(crate) struct Runtime {
    gates: Mutex<BTreeMap<Channel, BTreeMap<String, Gate>>>,
    server: Mutex<BTreeMap<String, Vec<String>>>,
}

impl Runtime {
    pub(crate) fn release(&self, channel: Channel, key: String, call: NonZeroU64, ok: bool) {
        let mut gates = self.gates.lock().expect("probe gates lock poisoned");
        let gate = gates.entry(channel).or_default().entry(key).or_default();
        if let Some(waiter) = gate.waiters.remove(&call) {
            // A cancelled call still owns this number; never transfer its release.
            let _ = waiter.send(ok);
        } else if call.get() > gate.calls {
            gate.outcomes.insert(call, ok);
        }
    }

    pub(crate) fn wait(
        &self,
        channel: Channel,
        key: &str,
    ) -> impl Future<Output = bool> + Send + 'static {
        // Allocate the number now, even if the returned future is never polled.
        let outcome = {
            let mut gates = self.gates.lock().expect("probe gates lock poisoned");
            let gates = gates.entry(channel).or_default();
            let gate = if gates.contains_key(key) {
                gates.get_mut(key).expect("probe gate exists")
            } else {
                gates.entry(key.to_owned()).or_default()
            };
            gate.calls = gate
                .calls
                .checked_add(1)
                .expect("probe call number exhausted");
            let call = NonZeroU64::new(gate.calls).expect("probe call number is positive");
            match gate.outcomes.remove(&call) {
                Some(ok) => Ok(ok),
                None => {
                    let (sender, receiver) = oneshot::channel();
                    gate.waiters.insert(call, sender);
                    Err(receiver)
                }
            }
        };
        async move {
            match outcome {
                Ok(ok) => ok,
                Err(receiver) => receiver
                    .await
                    .expect("probe gate sender dropped without release"),
            }
        }
    }

    pub(crate) fn append(&self, key: &str, value: String) {
        let mut server = self.server.lock().expect("probe server lock poisoned");
        if let Some(values) = server.get_mut(key) {
            values.push(value);
        } else {
            server.insert(key.to_owned(), vec![value]);
        }
    }

    pub(crate) fn fetch(
        self: Arc<Self>,
        key: String,
    ) -> app_control::Fetch<ServerValue, super::RemoteError> {
        let values = self
            .server
            .lock()
            .expect("probe server lock poisoned")
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let gate = self.wait(Channel::Fetch, &key);
        app_control::Fetch::new(async move {
            if !gate.await {
                return Err(super::RemoteError::RemoteRejected {
                    message: format!("Probe fetch rejected for {key}"),
                    id: key,
                });
            }
            Ok(ServerValue { key, values })
        })
    }
}
