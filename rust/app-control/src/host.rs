//! Scope-owned native host. The application (`Control`) owns its tasks and polling
//! schedules; developer control is an optional transport whose pause, failure or drop
//! never stops them. The host scope shuts the application down at its true exit.
use super::*;

/// Developer transport only. Dropping it closes the broker socket and its
/// subscription/wait workers; application tasks and polls keep running until
/// `Control::shutdown`.
pub struct DevSession {
    pub(crate) task: tokio::task::JoinHandle<Result<()>>,
}
impl DevSession {
    pub async fn closed(&mut self) -> Result<()> {
        (&mut self.task)
            .await
            .map_err(|e| Error::new("InstanceDisconnected", e.to_string()))?
    }
}
impl Drop for DevSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl<S: Send + 'static> Control<S> {
    /// Invokes `command` every `every` (first tick after one interval, missed ticks
    /// skipped) until the application shuts down. A schedule is not a task: idle waits
    /// only for work its ticks start, never for the schedule itself.
    pub fn poll(&self, command: impl Into<String>, input: Value, every: Duration) -> Result<()> {
        if every.is_zero() {
            return Err(invalid("poll interval must be positive"));
        }
        let command = command.into();
        // One lock covers the closed check and registration, so shutdown cannot miss it.
        let mut g = self.shared.lock();
        if g.closed {
            return Err(Error::new(
                "InstanceDisconnected",
                "application has shut down",
            ));
        }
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
        let control = self.clone();
        let poll = tokio::spawn(async move {
            let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let _ = control
                    .call("app.invoke", json!({"name":command,"input":input}))
                    .await;
            }
        });
        g.polls.push(poll.abort_handle());
        Ok(())
    }
}

/// Publishes the initial frame, then reacts to state or Ctrl-C. Owns the application for
/// the host scope; see [`run_with`].
pub async fn run<S: Send + 'static>(
    app: Control<S>,
    render: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    run_with(app, |_| Ok(()), render).await
}

/// `configure` registers app-owned work such as [`Control::poll`] before developer
/// control is enabled. Whether this returns (Ctrl-C, configure, frame or render error)
/// or its future is dropped, the application shuts down: pending tasks fail and polls
/// stop. Unavailable or disconnected developer control never ends the host.
pub async fn run_with<S: Send + 'static>(
    app: Control<S>,
    configure: impl FnOnce(&Control<S>) -> Result<()>,
    render: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let lifetime = Lifetime { app };
    configure(&lifetime.app)?;
    let session = lifetime.app.enable();
    run_session(lifetime, session, render).await
}

/// Host-scope ownership of the application: dropping it shuts the application down.
struct Lifetime<S: Send + 'static> {
    app: Control<S>,
}
impl<S: Send + 'static> Drop for Lifetime<S> {
    fn drop(&mut self) {
        self.app.shutdown();
    }
}

async fn run_session<S: Send + 'static>(
    lifetime: Lifetime<S>,
    mut session: DevSession,
    mut render: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let mut frames = lifetime.app.watch::<Value>();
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
    use std::sync::Arc;
    use tokio::sync::Notify;

    #[derive(Serialize, Deserialize, JsonSchema)]
    struct Empty {}

    /// `start` spawns one task held until `release` is notified.
    fn held_app(release: Arc<Notify>) -> Control<u64> {
        App::new("host", 0u64)
            .query::<Empty, u64>("count", "Count", |state, _| *state)
            .command::<Empty, ()>("increment", "Increment", |state, _, _| {
                *state += 1;
                Ok(())
            })
            .command::<Empty, TaskRef>("start", "Start held work", move |_, _, tasks| {
                let release = release.clone();
                Ok(tasks.spawn(async move {
                    release.notified().await;
                    Ok::<(), Error>(())
                }))
            })
            .build()
    }

    fn unavailable_session() -> DevSession {
        DevSession {
            task: tokio::spawn(async {
                Err(Error::new(
                    "CapabilityUnavailable",
                    "Developer control disabled",
                ))
            }),
        }
    }

    async fn start(app: &Control<u64>) -> u64 {
        app.call("app.invoke", json!({"name":"start"}))
            .await
            .unwrap()["result"]["id"]
            .as_u64()
            .unwrap()
    }

    async fn status(app: &Control<u64>, id: u64) -> String {
        let tasks = app.call("app.tasks", json!({})).await.unwrap();
        tasks["value"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .expect("task remains readable")["status"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn count(app: &Control<u64>) -> u64 {
        app.call("app.query", json!({"name":"count"}))
            .await
            .unwrap()["value"]
            .as_u64()
            .unwrap()
    }

    async fn next_tick(app: &Control<u64>) {
        let before = count(app).await;
        while count(app).await <= before {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Shutdown is complete: work fails, new work is refused and no poll can tick again.
    async fn assert_shut_down(app: &Control<u64>, held: u64) {
        assert_eq!(status(app, held).await, "failed");
        assert_eq!(
            app.call("app.invoke", json!({"name":"increment"}))
                .await
                .unwrap_err()
                .tag,
            "InstanceDisconnected"
        );
        assert_eq!(
            app.poll("increment", json!({}), Duration::from_millis(1))
                .unwrap_err()
                .tag,
            "InstanceDisconnected"
        );
        while !app
            .shared
            .lock()
            .polls
            .iter()
            .all(tokio::task::AbortHandle::is_finished)
        {
            tokio::task::yield_now().await;
        }
        let sequence = app.shared.lock().sequence;
        let value = count(app).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(count(app).await, value);
        // Only the two reads above were logged: no poll tick invoked anything.
        assert_eq!(app.shared.lock().sequence, sequence + 2);
    }

    #[tokio::test]
    async fn unavailable_control_does_not_stop_native_frames() {
        let app = held_app(Arc::new(Notify::new()));
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let mut runner = tokio::spawn(run_session(
            Lifetime { app: app.clone() },
            unavailable_session(),
            move |frame| {
                send.send(frame).expect("frame receiver retained");
                Ok(())
            },
        ));
        assert_eq!(receive.recv().await.unwrap()["revision"], 0);
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut runner)
            .await
            .is_err());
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

    #[tokio::test]
    async fn dropping_the_transport_leaves_app_tasks_and_polls_running() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let release = Arc::new(Notify::new());
            let app = held_app(release.clone());
            let session = DevSession {
                task: tokio::spawn(std::future::pending::<Result<()>>()),
            };
            let held = start(&app).await;
            app.poll("increment", json!({}), Duration::from_millis(1))
                .unwrap();
            drop(session);
            next_tick(&app).await;
            assert_eq!(status(&app, held).await, "pending");
            release.notify_one();
            app.call("app.idle", json!({"timeoutMs":1000}))
                .await
                .unwrap();
            assert_eq!(status(&app, held).await, "done");
            next_tick(&app).await;
            app.shutdown();
        })
        .await
        .expect("transport drop test deadline");
    }

    #[tokio::test]
    async fn explicit_shutdown_fails_pending_work_and_stops_polls() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let app = held_app(Arc::new(Notify::new()));
            assert_eq!(
                app.poll("increment", json!({}), Duration::ZERO)
                    .unwrap_err()
                    .tag,
                "InvalidInput"
            );
            assert_eq!(
                app.poll("count", json!({}), Duration::from_millis(1))
                    .unwrap_err()
                    .tag,
                "UnknownOp"
            );
            let held = start(&app).await;
            app.poll("increment", json!({}), Duration::from_millis(1))
                .unwrap();
            next_tick(&app).await;
            app.shutdown();
            app.shutdown();
            assert_shut_down(&app, held).await;
        })
        .await
        .expect("shutdown test deadline");
    }

    #[tokio::test]
    async fn dropping_the_host_scope_shuts_down_pending_work() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let app = held_app(Arc::new(Notify::new()));
            let held = start(&app).await;
            app.poll("increment", json!({}), Duration::from_millis(1))
                .unwrap();
            let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
            let runner = tokio::spawn(run_session(
                Lifetime { app: app.clone() },
                unavailable_session(),
                move |frame| {
                    let _ = send.send(frame);
                    Ok(())
                },
            ));
            receive.recv().await.unwrap();
            next_tick(&app).await;
            assert_eq!(status(&app, held).await, "pending");
            runner.abort();
            assert!(runner.await.unwrap_err().is_cancelled());
            assert_shut_down(&app, held).await;
        })
        .await
        .expect("host drop test deadline");
    }

    #[tokio::test]
    async fn a_render_error_ends_the_host_and_shuts_down_the_app() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let app = held_app(Arc::new(Notify::new()));
            let held = start(&app).await;
            app.poll("increment", json!({}), Duration::from_millis(1))
                .unwrap();
            let error = run_session(Lifetime { app: app.clone() }, unavailable_session(), |_| {
                Err(Error::new("RenderFailed", "display lost"))
            })
            .await
            .unwrap_err();
            assert_eq!(error.tag, "RenderFailed");
            assert_shut_down(&app, held).await;
        })
        .await
        .expect("render error test deadline");
    }
}
