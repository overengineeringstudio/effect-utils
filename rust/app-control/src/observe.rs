use super::*;
use std::sync::Weak;
use tokio::sync::mpsc;

struct Entry {
    queries: Vec<QuerySelection>,
    sender: mpsc::UnboundedSender<Result<Value>>,
}

/// Empty registries allocate no storage and perform no projection work.
#[derive(Default)]
pub(super) struct Registry {
    next_id: u64,
    entries: BTreeMap<u64, Entry>,
}

/// Lossless, passive selected frames without retaining the application.
///
/// The initial frame and every subsequent publication are queued in order.
/// Consumers must drain this unbounded queue or drop the observation to unsubscribe.
pub struct Observation<S> {
    shared: Weak<Shared<S>>,
    id: u64,
    receiver: mpsc::UnboundedReceiver<Result<Value>>,
}

impl<S> Observation<S> {
    /// Returns the next selected J4 frame, including the initial passive snapshot.
    pub async fn next(&mut self) -> Result<Value> {
        self.receiver
            .recv()
            .await
            .ok_or_else(|| Error::new("InstanceDisconnected", "observation source closed"))?
    }

    /// Drains one already-published frame without waiting for another revision.
    pub fn try_next(&mut self) -> Result<Option<Value>> {
        match self.receiver.try_recv() {
            Ok(frame) => frame.map(Some),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => Err(Error::new(
                "InstanceDisconnected",
                "observation source closed",
            )),
        }
    }
}

impl<S> Drop for Observation<S> {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared
                .observers
                .lock()
                .expect("observation registry lock poisoned")
                .entries
                .remove(&self.id);
        }
    }
}

impl<S> Shared<S> {
    /// Called only under the application state lock, before publication unlocks.
    pub(super) fn publish_observations(&self, inner: &Inner<S>) {
        let mut registry = self
            .observers
            .lock()
            .expect("observation registry lock poisoned");
        registry.entries.retain(|_, entry| {
            let frame = inner
                .projections(&entry.queries)
                .map(|queries| json!({"revision": inner.revision, "queries": queries}));
            entry.sender.send(frame).is_ok()
        });
        if inner.closed {
            registry.entries.clear();
        }
    }
}

impl<S: Send + 'static> Control<S> {
    /// Subscribes atomically with a passive snapshot; never activates queries.
    pub fn observe(&self, queries: Vec<QuerySelection>) -> Result<Observation<S>> {
        let inner = self.shared.lock();
        if inner.closed {
            return Err(Error::new(
                "InstanceDisconnected",
                "application is shut down",
            ));
        }
        let frame = json!({"revision": inner.revision, "queries": inner.projections(&queries)?});
        let mut registry = self
            .shared
            .observers
            .lock()
            .expect("observation registry lock poisoned");
        let id = registry.next_id;
        registry.next_id += 1;
        let (sender, receiver) = mpsc::unbounded_channel();
        // The receiver is owned here, so sending the initial frame cannot fail.
        sender.send(Ok(frame)).expect("new observation receiver");
        registry.entries.insert(id, Entry { queries, sender });
        Ok(Observation {
            shared: Arc::downgrade(&self.shared),
            id,
            receiver,
        })
    }
}

impl<S: Send + 'static> TaskApp<S> {
    /// Observes the same committed frames as an external control, without activation.
    pub fn observe(&self, queries: Vec<QuerySelection>) -> Result<Observation<S>> {
        self.control.observe(queries)
    }
}
