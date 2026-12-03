#![allow(unexpected_cfgs)]

use app_control::serde_json::{self, json, Value};
use app_control::{app, Fetch, Result, TaskRef, Tasks};
use std::sync::Arc;
use tokio::sync::Semaphore;

#[derive(Debug, app_control::serde::Serialize, app_control::schemars::JsonSchema)]
#[serde(crate = "app_control::serde", tag = "_tag")]
#[schemars(crate = "app_control::schemars")]
enum LedgerError {
    Overdrawn { message: String, balance: i64 },
    Missing { message: String, index: usize },
    Rejected { message: String },
}
impl std::fmt::Display for LedgerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Overdrawn { message, .. }
            | Self::Missing { message, .. }
            | Self::Rejected { message } => formatter.write_str(message),
        }
    }
}

#[derive(Debug, app_control::serde::Serialize, app_control::schemars::JsonSchema)]
#[serde(crate = "app_control::serde", tag = "_tag")]
#[schemars(crate = "app_control::schemars")]
enum AuditError {
    AuditUnavailable { message: String },
}
impl std::fmt::Display for AuditError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::AuditUnavailable { message } = self;
        formatter.write_str(message)
    }
}

#[derive(Clone)]
struct Ledger {
    balance: i64,
    entries: Vec<String>,
    gate: Arc<Semaphore>,
}

/// Pure optimistic factory: borrowed command inputs in, replayable state transform out.
fn credit_overlay(amount: &i64, memo: &str) -> impl FnOnce(&mut Ledger) {
    let (amount, memo) = (*amount, format!("pending:{memo}"));
    move |state| {
        state.balance += amount;
        state.entries.push(memo);
    }
}

#[app(name = "ledger", errors = LedgerError)]
impl Ledger {
    /// Visible balance.
    fn balance(&self) -> i64 {
        self.balance
    }

    /// Visible journal entries.
    fn entries(&self) -> Vec<String> {
        self.entries.clone()
    }

    /// Withdraw from committed funds.
    fn withdraw(&mut self, amount: i64) -> Result<i64> {
        if amount > self.balance {
            return Err(LedgerError::Overdrawn {
                message: format!("cannot withdraw {amount}"),
                balance: self.balance,
            });
        }
        self.balance -= amount;
        Ok(self.balance)
    }

    /// Freeze the ledger through a plain standard Result.
    fn freeze(&mut self) -> std::result::Result<bool> {
        Err(LedgerError::Rejected {
            message: "frozen ledgers stay open".into(),
        })
    }

    /// Read one journal entry.
    fn entry(&self, index: usize) -> Result<String> {
        self.entries
            .get(index)
            .cloned()
            .ok_or_else(|| LedgerError::Missing {
                message: format!("no entry {index}"),
                index,
            })
    }

    /// Read the newest journal entry.
    fn newest(&self) -> Result<String> {
        self.entries
            .last()
            .cloned()
            .ok_or_else(|| LedgerError::Missing {
                message: "empty journal".into(),
                index: 0,
            })
    }

    /// Load the remote audit report.
    fn audit(&self) -> Fetch<String> {
        Fetch::new(async {
            Err(LedgerError::Rejected {
                message: "audit offline".into(),
            })
        })
    }

    /// Verify against the external auditor.
    #[errors(AuditError)]
    fn verify(&mut self) -> Result<(), app_control::Error> {
        Err(app_control::Error::from_tagged(
            AuditError::AuditUnavailable {
                message: "auditor unreachable".into(),
            },
        ))
    }

    /// Declare audit errors independently of the loader's Rust error type.
    #[errors(AuditError)]
    fn audit_override(&self) -> Fetch<String, app_control::Error> {
        Fetch::new(async { Ok("verified".into()) })
    }

    /// Reset with the generic runtime error.
    fn reset(&mut self) -> Result<(), app_control::Error> {
        Err(app_control::Error::new("ResetDenied", "reset disabled"))
    }

    /// Credit funds once the gated remote settlement succeeds.
    #[optimistic(credit_overlay)]
    fn credit(&mut self, tasks: &mut Tasks<Self>, amount: i64, memo: String) -> TaskRef {
        let gate = self.gate.clone();
        tasks.keyed(memo.clone()).spawn_with(move |app| async move {
            let _ = gate.acquire().await.map(|permit| permit.forget());
            if amount < 0 {
                return Err(LedgerError::Rejected {
                    message: format!("refused {memo}"),
                });
            }
            app.commit(move |state| {
                state.balance += amount;
                state.entries.push(memo);
            })
            .await;
            Ok(())
        })
    }
}

fn ledger() -> (LedgerApp, Arc<Semaphore>) {
    let gate = Arc::new(Semaphore::new(0));
    let app = Ledger {
        balance: 100,
        entries: Vec::new(),
        gate: gate.clone(),
    }
    .into_app();
    (app, gate)
}

fn errors_title(description: &Value, name: &str) -> Value {
    description["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == name)
        .unwrap_or_else(|| panic!("missing op {name}"))["errors"]["title"]
        .clone()
}

#[tokio::test]
async fn app_default_and_per_operation_errors_reach_schema_and_wire() {
    let (app, _) = ledger();
    let description = app.rpc("app.describe", json!({})).await.unwrap();
    for (name, title) in [
        ("withdraw", "LedgerError"),
        ("freeze", "LedgerError"),
        ("entry", "LedgerError"),
        ("newest", "LedgerError"),
        ("audit", "LedgerError"),
        ("credit", "LedgerError"),
        ("verify", "AuditError"),
        ("reset", "Error"),
        ("auditOverride", "AuditError"),
    ] {
        assert_eq!(errors_title(&description, name), title, "{name}");
    }

    let overdrawn = app.withdraw(500).await.unwrap_err();
    assert_eq!(overdrawn.tag, "Overdrawn");
    assert_eq!(overdrawn.message, "cannot withdraw 500");
    assert_eq!(overdrawn.data.unwrap()["balance"], 100);
    assert_eq!(app.snapshot().await.unwrap().revision, 0);
    assert_eq!(app.withdraw(40).await.unwrap().result, 60);
    assert_eq!(app.freeze().await.unwrap_err().tag, "Rejected");
    assert_eq!(app.verify().await.unwrap_err().tag, "AuditUnavailable");
    assert_eq!(app.reset().await.unwrap_err().tag, "ResetDenied");

    // Fallible synchronous queries fail on the wire instead of returning a Result payload.
    let missing = app.entry(3).await.unwrap_err();
    assert_eq!(missing.tag, "Missing");
    assert_eq!(missing.data.unwrap()["index"], 3);
    assert_eq!(app.newest().await.unwrap_err().tag, "Missing");
    let frame = serde_json::to_value(app.snapshot().await.unwrap()).unwrap();
    let entries = frame["queries"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["name"] == "balance"));
    assert!(!entries.iter().any(|entry| entry["name"] == "newest"));

    let pending = serde_json::to_value(app.audit().await.unwrap()).unwrap();
    assert_eq!(pending["value"]["_tag"], "Loading");
    app.rpc("app.idle", json!({})).await.unwrap();
    let failed = serde_json::to_value(app.audit().await.unwrap()).unwrap();
    assert_eq!(failed["value"]["_tag"], "Failure");
    assert_eq!(failed["value"]["error"]["tag"], "Rejected");

    let pending = serde_json::to_value(app.audit_override().await.unwrap()).unwrap();
    assert_eq!(pending["value"]["_tag"], "Loading");
    app.rpc("app.idle", json!({})).await.unwrap();
    let loaded = serde_json::to_value(app.audit_override().await.unwrap()).unwrap();
    assert_eq!(loaded["value"]["_tag"], "Success");
    assert_eq!(loaded["value"]["value"], "verified");
}

#[tokio::test]
async fn optimistic_factory_overlays_reads_until_its_task_settles() {
    let (app, gate) = ledger();
    let receipt = app.credit(50, "salary".into()).await.unwrap();
    assert_eq!(receipt.result.name, "credit");
    assert_eq!(app.balance().await.unwrap().value, 150);
    assert_eq!(app.entries().await.unwrap().value, ["pending:salary"]);
    let frame = app.snapshot().await.unwrap();
    assert_eq!(
        frame
            .queries
            .iter()
            .find(|entry| entry.name == "balance")
            .unwrap()
            .value,
        150
    );
    // Commands mutate committed state only, so the overlay cannot fund a withdrawal.
    let overdrawn = app.withdraw(120).await.unwrap_err();
    assert_eq!(overdrawn.data.unwrap()["balance"], 100);
    assert_eq!(app.newest().await.unwrap().value, "pending:salary");

    gate.add_permits(1);
    app.rpc("app.idle", json!({})).await.unwrap();
    assert_eq!(app.balance().await.unwrap().value, 150);
    assert_eq!(app.entries().await.unwrap().value, ["salary"]);
}

#[tokio::test]
async fn failed_optimistic_task_removes_only_its_overlay() {
    let (app, gate) = ledger();
    app.credit(-30, "refund".into()).await.unwrap();
    assert_eq!(app.balance().await.unwrap().value, 70);
    assert_eq!(app.entries().await.unwrap().value, ["pending:refund"]);

    gate.add_permits(1);
    app.rpc("app.idle", json!({})).await.unwrap();
    assert_eq!(app.balance().await.unwrap().value, 100);
    assert!(app.entries().await.unwrap().value.is_empty());
    let task = app.control().task("credit", "refund").value.unwrap();
    assert_eq!(task.status, "failed");
    assert_eq!(task.error.unwrap().tag, "Rejected");
}
