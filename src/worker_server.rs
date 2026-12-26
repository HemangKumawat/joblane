use crate::{
    keys::{KeyInput, Keys},
    state::ApiResult,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    sync::{Mutex, Notify, Semaphore},
    time::{Duration, sleep},
};
struct WorkerState {
    keys: Keys,
    stop: Notify,
    calls: AtomicUsize,
    test_only: bool,
    endpoint: String,
    token: String,
    terminal: Mutex<Option<Arc<std::sync::Mutex<crate::pty::Pty>>>>,
    viewers: Arc<Semaphore>,
}
async fn list(State(state): State<Arc<WorkerState>>) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"keys":state.keys.list().await?,"test_only":state.test_only,"billing":"Your own provider account; no fallback","calls":state.calls.load(Ordering::SeqCst)}),
    ))
}
async fn put(
    State(state): State<Arc<WorkerState>>,
    Path(provider): Path<String>,
    Json(input): Json<KeyInput>,
) -> ApiResult<StatusCode> {
    if state.test_only
        && (!input.key.starts_with("test-mock-")
            || ![
                "mock-ok",
                "mock-auth",
                "mock-quota",
                "mock-slow",
                "mock-invent",
                "mock-out-of-range",
            ]
            .contains(&input.model.as_str()))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "TEST workers accept only synthetic test-mock- keys and mock models. Real keys require a separate VM.",
        ));
    }
    let _guard = state.keys.operation.lock().await;
    state.keys.put(&provider, input).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn delete(
    State(state): State<Arc<WorkerState>>,
    Path(provider): Path<String>,
) -> ApiResult<StatusCode> {
    state.stop.notify_waiters();
    let _guard = state.keys.operation.lock().await;
    state.keys.delete(&provider).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn stop(State(state): State<Arc<WorkerState>>) -> StatusCode {
    state.stop.notify_waiters();
    StatusCode::NO_CONTENT
}
async fn complete(
    State(state): State<Arc<WorkerState>>,
    Json(input): Json<crate::ai::Prompt>,
) -> ApiResult<Json<Value>> {
    if input.prompt.is_empty()
        || input.prompt.len() > 2000
        || !crate::keys::PROVIDERS.contains(&input.provider.as_str())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Choose a connected provider and a prompt of 1–2000 bytes.",
        ));
    }
    let _guard = state.keys.operation.try_lock().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "An AI request is running. Stop it or wait.",
        )
    })?;
    let stopped = state.stop.notified();
    tokio::pin!(stopped);
    stopped.as_mut().enable();
    let (key, model) = state.keys.get(&input.provider).await?;
    if state.calls.fetch_add(1, Ordering::SeqCst) >= 10 && state.test_only {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "TEST worker request limit reached. No fallback was used.",
        ));
    }
    tokio::select! {
        biased;
        _ = &mut stopped => Err((StatusCode::CONFLICT,"AI request stopped. No fallback was used.")),
        result = crate::ai::complete(&input.provider,&key,&model,&input.prompt,state.test_only.then_some((state.endpoint.as_str(), state.token.as_str()))) => result.map(Json),
    }
}
// A real HTTP transport over the private Unix socket exercises the same provider request/response
// adapter without network access or credentials from an operator account.
async fn mock_provider(
    State(state): State<Arc<WorkerState>>,
    Path((provider, model)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (key, saved_model) = state.keys.get(&provider).await?;
    let bearer = format!("Bearer {key}");
    let expected = match provider.as_str() {
        "anthropic" | "google" => key.as_str(),
        _ => bearer.as_str(),
    };
    let name = match provider.as_str() {
        "anthropic" => "x-api-key",
        "google" => "x-goog-api-key",
        _ => "authorization",
    };
    if headers.get(name).and_then(|v| v.to_str().ok()) != Some(expected) || model != saved_model {
        return Err((StatusCode::UNAUTHORIZED, "Mock authentication mismatch."));
    }
    let valid = match provider.as_str() {
        "openai" => {
            body["input"].is_string()
                && body["model"] == model
                && body["store"] == false
                && body["max_output_tokens"] == 256
        }
        "openrouter" => {
            body["messages"][0]["content"].is_string()
                && body["model"] == model
                && body["provider"]["allow_fallbacks"] == false
        }
        "anthropic" => {
            body["messages"][0]["content"].is_string()
                && body["max_tokens"] == 256
                && headers
                    .get("anthropic-version")
                    .and_then(|v| v.to_str().ok())
                    == Some("2023-06-01")
        }
        "google" => {
            body["contents"][0]["parts"][0]["text"].is_string()
                && body["generationConfig"]["maxOutputTokens"] == 256
        }
        _ => false,
    };
    if !valid {
        return Err((StatusCode::BAD_REQUEST, "Mock provider schema mismatch."));
    }
    if model == "mock-auth" {
        return Err((StatusCode::UNAUTHORIZED, "Mock authentication failed."));
    }
    if model == "mock-quota" {
        return Err((StatusCode::TOO_MANY_REQUESTS, "Mock quota exhausted."));
    }
    if model == "mock-slow" {
        sleep(Duration::from_secs(10)).await;
    }
    let prompt = body["input"]
        .as_str()
        .or_else(|| body["messages"][0]["content"].as_str())
        .or_else(|| body["contents"][0]["parts"][0]["text"].as_str())
        .unwrap_or("");
    let text = if model == "mock-invent" {
        r#"{"cv":[999],"cover":[0],"invented":"Unprovided qualification"}"#
    } else if model == "mock-out-of-range" {
        r#"{"cv":[0],"cover":[999]}"#
    } else if prompt.starts_with("JOBLANE_EXTRACTIVE_V1") && prompt.contains("source-sentence") {
        // Not the deterministic first line, so e2e proves the AI's index choice is what gets used.
        r#"{"cv":[0],"cover":[1]}"#
    } else if prompt.starts_with("JOBLANE_EXTRACTIVE_V1") {
        r#"{"cv":[0,1],"cover":[0]}"#
    } else {
        "Mock provider connected. No external request or charge."
    };
    Ok(Json(match provider.as_str() {
        "openai" => json!({"output":[{"content":[{"type":"output_text","text":text}]}]}),
        "anthropic" => json!({"content":[{"type":"text","text":text}]}),
        "google" => json!({"candidates":[{"content":{"parts":[{"text":text}]}}]}),
        _ => json!({"choices":[{"message":{"content":text}}]}),
    }))
}
async fn terminal(
    State(state): State<Arc<WorkerState>>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let permit = state.viewers.clone().try_acquire_owned().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "Close another terminal tab first.",
        )
    })?;
    let mut terminal = state.terminal.lock().await;
    if let Some(pty) = terminal.as_ref() {
        let exited = pty
            .lock()
            .unwrap()
            .exited()
            .map_err(crate::state::internal)?;
        if exited {
            terminal.take();
        }
    }
    if terminal.is_none() {
        // Not spawn_blocking: bubblewrap --die-with-parent kills the shell when its spawning thread
        // exits, and Tokio retires idle blocking threads. Runtime threads live until shutdown.
        let pty = crate::pty::Pty::spawn().map_err(crate::state::internal)?;
        *terminal = Some(Arc::new(std::sync::Mutex::new(pty)));
    }
    let pty = terminal.as_ref().unwrap().clone();
    Ok(ws
        .protocols(["tty"])
        .max_message_size(8192)
        .max_frame_size(8192)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            crate::pty::bridge(socket, pty).await;
        })
        .into_response())
}
async fn authorize(
    State(state): State<Arc<WorkerState>>,
    request: Request,
    next: Next,
) -> Response {
    if !state.token.is_empty()
        && !request
            .headers()
            .get("x-joblane-worker")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|value| {
                crate::applications::hash(value.as_bytes())
                    == crate::applications::hash(state.token.as_bytes())
            })
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let ipc = PathBuf::from(std::env::var("JOBLANE_IPC").unwrap_or("/run/ipc".into()));
    let data = PathBuf::from(std::env::var("JOBLANE_WORKER_DATA").unwrap_or("/data".into()));
    let local = std::env::var("JOBLANE_LOCAL_WORKER").as_deref() == Ok("1");
    let tcp = if local {
        let listener = loop {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            if port >= 9999 {
                break listener;
            }
        };
        Some(listener)
    } else {
        None
    };
    let endpoint = tcp
        .as_ref()
        .map(|l| format!("http://{}", l.local_addr().unwrap()))
        .unwrap_or("http://worker".into());
    let token = if local {
        std::env::var("JOBLANE_WORKER_TOKEN")?
    } else {
        String::new()
    };
    if local && token.len() < 64 {
        return Err("Invalid worker capability".into());
    }
    let test_only = !local || std::env::var("JOBLANE_MOCK_AI").as_deref() == Ok("1");
    let state = Arc::new(WorkerState {
        keys: Keys::open(&data).await?,
        stop: Notify::new(),
        calls: AtomicUsize::new(0),
        test_only,
        endpoint,
        token,
        terminal: Mutex::new(None),
        viewers: Arc::new(Semaphore::new(4)),
    });
    let mut router = Router::new()
        .route("/keys", get(list))
        .route("/keys/{provider}", post(put).delete(delete))
        .route("/ai", post(complete))
        .route("/ai/stop", post(stop))
        .route("/terminal/ws", get(terminal));
    if test_only {
        router = router.route("/mock/{provider}/{model}", post(mock_provider));
    }
    let router = router
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn_with_state(state.clone(), authorize))
        .with_state(state.clone());
    let server = async {
        if let Some(listener) = tcp {
            println!("{}", listener.local_addr()?.port());
            axum::serve(listener, router).await?;
        } else {
            #[cfg(target_os = "linux")]
            axum::serve(
                tokio::net::UnixListener::bind(ipc.join("control.sock"))?,
                router,
            )
            .await?;
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (ipc, router);
                return Err::<(), Box<dyn std::error::Error>>(
                    "Synthetic multi-account worker requires Linux".into(),
                );
            }
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    };
    let mut stdin = tokio::io::stdin();
    let mut buf = [0u8; 1];
    use tokio::io::AsyncReadExt;
    let result = tokio::select! { result = server => result, read = stdin.read(&mut buf) => read.map(|_| ()).map_err(Into::into) };
    if let Some(terminal) = state.terminal.lock().await.take() {
        terminal.lock().unwrap().stop();
    }
    result
}
