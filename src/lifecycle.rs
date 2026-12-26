//! Native lifecycle commands authenticate the exact running instance; never signal a stored PID.
use crate::{
    state::{ApiResult, App},
    vault,
};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize, Serialize)]
pub struct Running {
    origin: String,
    instance: String,
}
pub async fn status(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Running>> {
    app.auth(&headers).await?;
    Ok(Json(Running {
        origin: app.origin.clone(),
        instance: app.instance.clone(),
    }))
}
#[derive(Deserialize)]
pub struct Stop {
    instance: String,
}
pub async fn stop(
    State(app): State<Arc<App>>,
    Query(input): Query<Stop>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    app.auth(&headers).await?;
    if input.instance != app.instance || !app.local_mode {
        return Ok(StatusCode::CONFLICT);
    }
    app.stopping.notify_one();
    Ok(StatusCode::NO_CONTENT)
}
pub fn record(app: &App) -> Result<()> {
    if app.local_mode {
        // Disposable record, atomically replaced. Only user state/keys require a durable sync.
        let temporary = app.data_dir.join(format!(".running-{}.tmp", app.instance));
        let file = vault::private_options()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        serde_json::to_writer(
            file,
            &Running {
                origin: app.origin.clone(),
                instance: app.instance.clone(),
            },
        )?;
        std::fs::rename(temporary, app.data_dir.join("running.json"))?;
    }
    Ok(())
}
async fn connection() -> Result<(reqwest::Client, Running, String)> {
    let path = crate::runtime::state_dir().join("running.json");
    let record: Running = serde_json::from_slice(&std::fs::read(path)?)?;
    let url = reqwest::Url::parse(&record.origin)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Invalid local instance record".into());
    }
    let token = crate::applications::hash(&vault::key(
        &crate::runtime::state_dir().join("launch-token"),
    )?);
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?;
    // Another OS user may hold the recorded port after a stop: the listener must prove it wrote
    // the owner-only record before the reusable launch token is sent.
    let nonce = crate::state::id();
    let proof = client
        .get(format!("{}/api/lifecycle/hello?{nonce}", record.origin))
        .send()
        .await
        .map_err(|_| "Owned Joblane is not running")?
        .text()
        .await?;
    if proof != crate::applications::hash(format!("{}:{nonce}", record.instance).as_bytes()) {
        return Err("Listener did not prove it is this installation; launch token withheld".into());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .default_headers(
            [(
                axum::http::HeaderName::from_static("x-joblane-launch"),
                token.parse()?,
            )]
            .into_iter()
            .collect(),
        )
        .build()?;
    let response = client
        .get(format!("{}/?token={token}", record.origin))
        .send()
        .await
        .map_err(|_| "Owned Joblane is not running")?;
    if response.status() != StatusCode::SEE_OTHER {
        return Err("Owned launch token was refused".into());
    }
    let cookie = response
        .headers()
        .get("set-cookie")
        .ok_or("Missing local cookie")?
        .to_str()?
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let live: Running = client
        .get(format!("{}/api/lifecycle", record.origin))
        .header("cookie", &cookie)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if live.instance != record.instance || live.origin != record.origin {
        return Err("Instance changed; retry with the current record".into());
    }
    Ok((client, record, cookie))
}
pub async fn command(name: &str) -> Result<()> {
    let state_path = crate::runtime::state_dir();
    if !state_path.is_absolute()
        || state_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("State must be an absolute path without traversal".into());
    }
    match name {
        "start" => {
            if connection().await.is_ok() {
                return Err("Joblane is already running".into());
            }
            let state = crate::runtime::state_dir();
            vault::private_dir(&state)?;
            let log = vault::private_options()
                .create(true)
                .append(true)
                .open(state.join("stderr.log"))?;
            let mut command = tokio::process::Command::new(std::env::current_exe()?);
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log);
            #[cfg(unix)]
            command.process_group(0);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.as_std_mut().creation_flags(0x08000000);
            }
            let mut child = command.spawn()?;
            for _ in 0..100 {
                if let Some(status) = child.try_wait()? {
                    return Err(format!(
                        "Startup exited ({status}); see {}",
                        state.join("stderr.log").display()
                    )
                    .into());
                }
                if let Ok((_, record, _)) = connection().await {
                    let token =
                        crate::applications::hash(&vault::key(&state.join("launch-token"))?);
                    println!("Joblane: {}/?token={token}", record.origin);
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            child.kill().await?;
            child.wait().await?;
            Err("Startup timed out; see the state folder's stderr.log".into())
        }
        "status" => {
            let (_, record, _) = connection().await?;
            println!("Joblane is running at {}", record.origin);
            Ok(())
        }
        "stop" => {
            let (client, record, cookie) = connection().await?;
            client
                .post(format!(
                    "{}/api/lifecycle?instance={}",
                    record.origin, record.instance
                ))
                .header("cookie", cookie)
                .header("origin", &record.origin)
                .send()
                .await?
                .error_for_status()?;
            // Shutdown is complete only when the state lock is free, including all PTY children.
            for _ in 0..100 {
                let file = vault::private_options()
                    .read(true)
                    .write(true)
                    .open(crate::runtime::state_dir().join("instance.lock"))?;
                if file.try_lock().is_ok() {
                    println!("Joblane stopped.");
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err("Shutdown is still in progress; no unrelated process was signalled".into())
        }
        "uninstall" => {
            if connection().await.is_ok() {
                Box::pin(command("stop")).await?;
            }
            let state = crate::runtime::state_dir();
            let _state_lock = if state.exists() {
                let lock = vault::private_options()
                    .read(true)
                    .write(true)
                    .open(state.join("instance.lock"))?;
                lock.try_lock()
                    .map_err(|_| "State is still in use; uninstall refused")?;
                Some(lock) // Hold it through removal so another writer cannot enter between check/delete.
            } else {
                None
            };
            if std::env::args().nth(2).as_deref() == Some("--delete-data") {
                // The exact paths must be visible before the user requests this destructive option.
                let instance = crate::applications::hash(state.as_os_str().as_encoded_bytes());
                let secrets = std::env::var_os("JOBLANE_SECRETS_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        crate::runtime::home()
                            .join(".config/joblane")
                            .join(&instance[..16])
                    });
                if std::fs::read(secrets.join("joblane-keys"))? != b"joblane-key-store-v1"
                    || !state.join("joblane.sqlite").is_file()
                {
                    return Err("Refusing to delete folders without this installation's state and key markers".into());
                }
                for path in [&state, &secrets] {
                    if !path.is_absolute()
                        || path.parent().is_none()
                        || path == &crate::runtime::home()
                        || path.components().count() < 4
                        || path
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                        || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
                    {
                        return Err("Refusing unsafe data deletion path".into());
                    }
                }
                // A custom JOBLANE_STATE_DIR/JOBLANE_SECRETS_DIR may be a shared folder: delete it
                // only when every top-level entry is one Joblane creates.
                let owned = |name: &str| {
                    matches!(
                        name,
                        "joblane.sqlite"
                            | "joblane.sqlite-wal"
                            | "joblane.sqlite-shm"
                            | "joblane.sqlite-journal"
                            | "launch-token"
                            | "instance.lock"
                            | "running.json"
                            | "stderr.log"
                            | "workers"
                            | "joblane-keys"
                            | "accounts"
                            | "backup.key"
                            | "deletions.jsonl"
                            | "invites.txt"
                    ) || name.ends_with(".png")
                        || (name.starts_with('.') && name.ends_with(".tmp"))
                        || (name.starts_with("worker-") && name.ends_with(".key"))
                };
                for path in [&state, &secrets] {
                    for entry in std::fs::read_dir(path)? {
                        let name = entry?.file_name();
                        if !name.to_str().is_some_and(owned) {
                            return Err(format!(
                                "Refusing to delete {}: it also holds {name:?}, which Joblane did not create",
                                path.display()
                            )
                            .into());
                        }
                    }
                }
                for path in [&state, &secrets] {
                    println!("Deleting {}", path.display());
                    std::fs::remove_dir_all(path)?;
                }
                println!(
                    "Deleted this installation's state and keys. User exports and external backups are retained."
                );
            } else if std::env::args().nth(2).is_some() {
                return Err("Use uninstall [--delete-data]".into());
            }
            let executable = std::env::current_exe()?;
            #[cfg(unix)]
            std::fs::remove_file(&executable)?;
            #[cfg(windows)]
            {
                // Windows cannot unlink a running executable. Pass the literal path as an argument.
                tokio::process::Command::new("powershell.exe").args(["-NoProfile","-Command", "Wait-Process -Id ([int]$env:JOBLANE_DELETE_PID) -ErrorAction SilentlyContinue; Remove-Item -LiteralPath $env:JOBLANE_DELETE_BINARY -ErrorAction Stop"])
                    .env("JOBLANE_DELETE_PID", std::process::id().to_string()).env("JOBLANE_DELETE_BINARY", &executable)
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn()?;
            }
            println!("Joblane uninstalled. Data is kept unless --delete-data was supplied.");
            Ok(())
        }
        _ => Err("Use start, stop, status or uninstall [--delete-data]".into()),
    }
}
