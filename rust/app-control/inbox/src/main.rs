#![forbid(unsafe_code)]
use inbox::{Inbox, InboxApp};
use serde::de::DeserializeOwned;
use std::io::{BufRead, IsTerminal};

type MainResult<T, E = Box<dyn std::error::Error + Send + Sync>> = Result<T, E>;

fn argument<T: DeserializeOwned>(word: Option<&str>) -> MainResult<T> {
    let word = word.ok_or("missing argument")?;
    let value = match word {
        "true" => serde_json::Value::Bool(true),
        "false" => serde_json::Value::Bool(false),
        _ => serde_json::Value::String(word.into()),
    };
    Ok(serde_json::from_value(value)?)
}

/// Human input parsing calls only the macro-generated typed handle methods.
async fn act(app: &InboxApp, line: &str, detail: &mut Option<String>) -> MainResult<()> {
    let mut words = line.split_whitespace();
    match words.next().unwrap_or("") {
        "open" => {
            app.open(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "markUnread" => {
            app.mark_unread(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "archive" => {
            app.archive(
                argument(words.next())?,
                argument(words.next().or(Some("list")))?,
            )
            .await
            .map_err(|e| e.message)?;
        }
        "unarchive" => {
            app.unarchive(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "undo" => {
            app.undo().await.map_err(|e| e.message)?;
        }
        "dismissToast" => {
            app.dismiss_toast().await.map_err(|e| e.message)?;
        }
        "setFolder" => {
            app.set_folder(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "setFilter" => {
            app.set_filter(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "setTheme" => {
            app.set_theme(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "setDensity" => {
            app.set_density(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "setSettingsOpen" => {
            app.set_settings_open(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "sync" => {
            app.sync().await.map_err(|e| e.message)?;
        }
        "starRemote" => {
            app.star_remote(argument(words.next())?, argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "refetchDetail" => {
            app.refetch_detail(argument(words.next())?)
                .await
                .map_err(|e| e.message)?;
        }
        "detail" => {
            let id: String = argument(words.next())?;
            let receipt = app.detail_view(id.clone()).await.map_err(|e| e.message)?;
            println!("server-detail: {}", serde_json::to_string(&receipt)?);
            *detail = Some(id);
        }
        "" => {}
        _ => return Err("unknown command; use one of the displayed commands".into()),
    }
    Ok(())
}

fn render(frame: &serde_json::Value) -> app_control::Result<()> {
    let queries = frame["queries"]
        .as_array()
        .ok_or_else(|| app_control::Error::new("InvalidFrame", "Expected query entries"))?;
    let query = |name: &str| {
        queries
            .iter()
            .find(|entry| entry["name"] == name)
            .map(|entry| &entry["value"])
    };
    println!("\nInbox · revision {}", frame["revision"]);
    for name in ["view", "counts", "stars"] {
        if let Some(value) = query(name) {
            println!("{name}: {value}");
        }
    }
    if let Some(rows) = query("items").and_then(serde_json::Value::as_array) {
        println!("items({}):", rows.len());
        for item in rows.iter().take(5) {
            println!(
                "{}  {}  {}",
                if item["unread"] == true {
                    "unread"
                } else {
                    "read  "
                },
                item["id"],
                item["title"]
            );
        }
        if rows.len() > 5 {
            println!("+ {} more", rows.len() - 5);
        }
    }
    if let Some(detail) = query("selection").filter(|value| !value.is_null()) {
        println!("detail: {detail}");
    }
    println!(
        "Commands: open ID, markUnread ID, archive ID [list|detail], unarchive ID, undo, dismissToast, setFolder all|work|personal, setFilter all|unread|archived, setTheme light|dark, setDensity comfortable|compact, setSettingsOpen true|false, sync, detail ID, refetchDetail ID, starRemote ID true|false; quit"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> MainResult<()> {
    let app = Inbox::default().into_app();
    if std::env::args().any(|arg| arg == "--typescript") {
        print!("{}", app.typescript().await.map_err(|e| e.message)?);
        return Ok(());
    }
    let interactive =
        std::io::stdin().is_terminal() && !std::env::args().any(|arg| arg == "--headless");
    let poll_every = std::env::args()
        .find_map(|arg| arg.strip_prefix("--poll-sync-ms=").map(str::to_owned))
        .map(|milliseconds| {
            milliseconds
                .parse::<u64>()
                .map(std::time::Duration::from_millis)
        })
        .transpose()?;
    let (tx, mut input) = tokio::sync::mpsc::channel::<String>(32);
    if interactive {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if tx.blocking_send(line).is_err() {
                    break;
                }
            }
        });
    }
    let (rendered, mut updates) = tokio::sync::mpsc::channel(1);
    let polling_app = app.control();
    let host = app_control::host::run_with(
        app.control(),
        move |session| {
            if let Some(every) = poll_every {
                session.poll(polling_app, "sync", serde_json::json!({}), every)?;
            }
            Ok(())
        },
        move |frame| {
            if interactive {
                render(&frame)?;
                let _ = rendered.try_send(());
            }
            Ok(())
        },
    );
    let commands = async {
        if !interactive {
            return std::future::pending::<MainResult<()>>().await;
        }
        let mut detail = None;
        loop {
            tokio::select! {
                Some(line) = input.recv(), if interactive => {
                    if line.trim() == "quit" { return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(()); }
                    if let Err(error) = act(&app, &line, &mut detail).await {
                        eprintln!("ERROR {error}\nfix: enter a displayed command with its required arguments");
                    }
                }
                Some(()) = updates.recv(), if interactive => {
                    if let Some(id) = &detail {
                        let receipt = app.detail_view(id.clone()).await.map_err(|error| error.message)?;
                        println!("server-detail: {}", serde_json::to_string(&receipt)?);
                    }
                }
            }
        }
    };
    tokio::select! {
        result = host => result.map_err(|error| error.message.into()),
        result = commands => result,
    }
}
