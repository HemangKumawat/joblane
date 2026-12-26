use crate::state::{ApiResult, id, internal};
use serde_json::{Value, json};
use std::{collections::HashMap, process::Stdio, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::{Mutex, Notify, oneshot},
    time::{Duration, timeout},
};

pub struct Worker {
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    pub state: Mutex<Value>,
    stop: Notify,
    done: Notify,
    closed: std::sync::atomic::AtomicBool,
}

impl Worker {
    pub async fn spawn(
        app: &Arc<crate::state::App>,
        job: &str,
        page: &str,
        owner: &str,
        scenario: &str,
        application: Option<Value>,
    ) -> ApiResult<Arc<Self>> {
        let mut command = Command::new(std::env::current_exe().map_err(internal)?);
        command.env_clear();
        crate::runtime::browser_env(&mut command);
        let mut child = command
            .arg("--browser-worker")
            .arg(
                json!({"job":job,"page":page,"scenario":scenario,"origin":app.fixture_origin})
                    .to_string(),
            )
            .current_dir(&app.data_dir)
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(internal)?;
        let mut stdin = child.stdin.take().unwrap();
        if let Some(application) = application {
            stdin
                .write_all(format!("{}\n", json!({"application":application})).as_bytes())
                .await
                .map_err(internal)?;
        }
        let stdout = child.stdout.take().unwrap();
        let state = json!({"id":job,"page":page,"status":"starting","reason":"Starting an isolated synthetic form.","origin":app.fixture_origin,"scenario":scenario});
        sqlx::query("INSERT INTO runs(id,owner,state) VALUES(?,?,?)")
            .bind(job)
            .bind(owner)
            .bind(app.vault.encode(owner, "run", job, &state)?)
            .execute(&app.db)
            .await
            .map_err(internal)?;
        let worker = Arc::new(Self {
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            state: Mutex::new(state),
            stop: Notify::new(),
            done: Notify::new(),
            closed: std::sync::atomic::AtomicBool::new(false),
        });
        let cloned = worker.clone();
        let db = app.db.clone();
        let owner = owner.to_owned();
        let vault = app.vault.clone();
        let job = job.to_owned();
        let screenshot = app.data_dir.join(format!("{job}.png"));
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                let line = tokio::select! { line=lines.next_line()=>line, _=cloned.stop.notified()=>break };
                match line {
                    Ok(Some(line)) => {
                        let event: Value = match serde_json::from_str(&line) {
                            Ok(v) => v,
                            Err(e) => {
                                eprintln!("Invalid worker protocol: {e}");
                                break;
                            }
                        };
                        if let Some(request) = event["reply"].as_str() {
                            if let Some(tx) = cloned.pending.lock().await.remove(request) {
                                let _ = tx.send(event);
                            }
                        } else if event["event"] == "state" {
                            let mut state = cloned.state.lock().await;
                            if let Some(png) = event["screenshot"].as_str() {
                                use base64::Engine;
                                let result = base64::engine::general_purpose::STANDARD
                                    .decode(png)
                                    .map_err(|e| e.to_string())
                                    .and_then(|bytes| {
                                        let encrypted = vault
                                            .encrypt_file(&owner, &job, &bytes)
                                            .map_err(|e| e.1.to_string())?;
                                        crate::vault::write_private_replace(&screenshot, &encrypted)
                                            .map_err(|e| e.to_string())
                                    });
                                if let Err(e) = result {
                                    eprintln!("Confirmation evidence write failed: {e}");
                                    state["evidence_error"] =
                                        json!("Could not save confirmation screenshot.");
                                }
                            }
                            if let Some(fields) = event["state"].as_object() {
                                for (key, value) in fields {
                                    state[key] = value.clone();
                                }
                            }
                            let encoded = match vault.encode(&owner, "run", &job, &state) {
                                Ok(v) => v,
                                Err(e) => {
                                    eprintln!("Receipt encryption failed: {}", e.1);
                                    break;
                                }
                            };
                            if let Err(e) =
                                sqlx::query("UPDATE runs SET state=? WHERE id=? AND owner=?")
                                    .bind(encoded)
                                    .bind(&job)
                                    .bind(&owner)
                                    .execute(&db)
                                    .await
                            {
                                eprintln!("Run receipt persistence failed: {e}");
                                state["status"] = json!("failed");
                                state["reason"] = json!(
                                    "Receipt storage failed. Cancel and use the manual pack."
                                );
                                break;
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("Worker protocol read failed: {e}");
                        break;
                    }
                }
            }
            // Dropping the child kills only this owned worker; its parent-death pipe closes Chromium.
            if let Err(e) = child.kill().await
                && e.kind() != std::io::ErrorKind::InvalidInput
            {
                eprintln!("Worker stop: {e}");
            }
            if let Err(e) = child.wait().await {
                eprintln!("Worker wait failed: {e}");
            }
            // Finished runs stay in the jobs map; keeping their stdin open would leak one pipe
            // descriptor per run until the gateway hits its open-file limit.
            cloned.stdin.lock().await.take();
            cloned.pending.lock().await.clear();
            let mut state = cloned.state.lock().await;
            if ![
                "completed",
                "cancelled",
                "failed",
                "submitted-unconfirmed",
                "expired",
            ]
            .contains(&state["status"].as_str().unwrap_or(""))
            {
                // A stop mid-submission may already have reached the form: never suggest a retry.
                let (status, reason) = if state["status"] == "submitting" {
                    (
                        "submitted-unconfirmed",
                        "Browser worker stopped during submission. The form may have accepted it; do not retry automatically.",
                    )
                } else {
                    (
                        "failed",
                        "Browser worker stopped. Use the manual pack or start a fresh run.",
                    )
                };
                state["status"] = json!(status);
                state["reason"] = json!(reason);
                let encoded = vault.encode(&owner, "run", &job, &state);
                if let Err(e) = &encoded {
                    eprintln!("Failed-state encryption: {}", e.1);
                }
                if let Ok(encoded) = encoded
                    && let Err(e) = sqlx::query("UPDATE runs SET state=? WHERE id=? AND owner=?")
                        .bind(encoded)
                        .bind(job)
                        .bind(owner)
                        .execute(&db)
                        .await
                {
                    eprintln!("Failed-state persistence: {e}");
                }
            }
            cloned
                .closed
                .store(true, std::sync::atomic::Ordering::Release);
            cloned.done.notify_waiters();
        });
        Ok(worker)
    }

    pub async fn stop(&self) {
        self.stop.notify_one();
        loop {
            let done = self.done.notified();
            if self.closed.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            done.await;
        }
    }
    pub async fn call(&self, mut command: Value) -> ApiResult<Value> {
        let request = id();
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            if pending.len() >= 8 {
                return Err((
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    "Too many page actions. Wait a moment and retry.",
                ));
            }
            pending.insert(request.clone(), tx);
        }
        command["id"] = json!(request);
        let line = format!("{command}\n");
        let written = match self.stdin.lock().await.as_mut() {
            Some(stdin) => stdin.write_all(line.as_bytes()).await,
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        };
        if let Err(e) = written {
            self.pending.lock().await.remove(&request);
            return Err(internal(e));
        }
        let result = timeout(Duration::from_secs(12), rx).await;
        self.pending.lock().await.remove(&request);
        let value = result.map_err(internal)?.map_err(internal)?;
        if value["not_sent"] == true {
            return Err((
                axum::http::StatusCode::PRECONDITION_FAILED,
                "Send did not start and nothing was submitted. Complete any check, review the form, then Send again.",
            ));
        }
        if value["ok"] == false {
            // Worker messages are fixed strings; never expose browser stacks or local paths.
            return Err((
                axum::http::StatusCode::CONFLICT,
                "Page is paused or unavailable. Reconnect, solve the check, then Resume; or use the manual pack.",
            ));
        }
        Ok(value["result"].clone())
    }
}
