use super::*;

/// Weak observation of task outcomes; does not keep an application alive.
///
/// Fetch loaders receive this restricted context, not a control handle. Its
/// asynchronous wait is polled after the loader releases its state borrow;
/// synchronous app-locking methods are deliberately unavailable.
///
/// ```compile_fail,E0599
/// use app_control::{App, Error, Fetch};
/// App::new("safe-loader", ()).async_query_with::<(), (), Error>(
///     "load", "Cannot synchronously re-enter the application",
///     |_, (), observer| {
///         observer.shutdown();
///         Fetch::new(async { Ok(()) })
///     },
/// );
/// ```
pub struct TaskObserver<S> {
    shared: std::sync::Weak<Shared<S>>,
}
impl<S> Clone for TaskObserver<S> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
        }
    }
}
impl<S: Send + 'static> TaskObserver<S> {
    /// Subscribes atomically with the pending check. A terminal outcome survives
    /// history eviction for existing subscribers; dropping a waiter unsubscribes.
    pub async fn wait(&self, id: u64) -> Result<Task> {
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| Error::new("InstanceDisconnected", "task source closed"))?;
        let mut completion = {
            let mut inner = shared.lock();
            let task = inner
                .tasks
                .iter()
                .find(|task| task.id == id)
                .ok_or_else(|| Error::new("UnknownTask", format!("unknown task {id}")))?;
            if task.status != "pending" {
                return Ok(task.clone());
            }
            inner
                .completions
                .entry(id)
                .or_insert_with(|| watch::channel(None).0)
                .subscribe()
        };
        drop(shared);
        loop {
            let task = completion.borrow().clone();
            if let Some(task) = task {
                // Settlement wakes subscribers under the publication lock. Crossing
                // that lock prevents observing terminal data before its frame.
                if let Some(shared) = self.shared.upgrade() {
                    drop(shared.lock());
                }
                return Ok(task);
            }
            completion
                .changed()
                .await
                .map_err(|_| Error::new("InstanceDisconnected", "task source closed"))?;
        }
    }
}
impl<S: Send + 'static> Control<S> {
    pub fn task_observer(&self) -> TaskObserver<S> {
        TaskObserver {
            shared: Arc::downgrade(&self.shared),
        }
    }
}
impl<S: Send + 'static> TaskApp<S> {
    pub fn task_observer(&self) -> TaskObserver<S> {
        self.control.task_observer()
    }
}
