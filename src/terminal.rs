use crate::{
    state::{ApiResult, App, internal},
    test_worker::TestWorker,
};
use axum::{
    body::Body,
    extract::{
        Request, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

pub(crate) async fn worker(app: &Arc<App>, headers: &HeaderMap) -> ApiResult<Arc<TestWorker>> {
    let user = app.auth(headers).await?;
    let existing = app.terminals.lock().await.get(&user).cloned();
    if let Some(worker) = existing {
        if matches!(worker.child.lock().await.try_wait(), Ok(None)) {
            return Ok(worker);
        }
        // An exited worker never answers again. Replace it, or every terminal, key and AI call
        // fails with "Worker request stopped" until Joblane restarts.
        eprintln!("Terminal worker exited; starting a new one.");
        let mut terminals = app.terminals.lock().await;
        if terminals
            .get(&user)
            .is_some_and(|w| Arc::ptr_eq(w, &worker))
        {
            terminals.remove(&user);
        }
        drop(terminals);
        worker.stop().await;
    }
    let worker = TestWorker::spawn(app, &user).await?;
    if let Err(error) = app.auth(headers).await {
        worker.stop().await;
        return Err(error);
    }
    app.terminals.lock().await.insert(user, worker.clone());
    Ok(worker)
}
pub async fn api(State(app): State<Arc<App>>, request: Request) -> ApiResult<Response> {
    let guard = app.transition(request.headers()).await?;
    let worker = worker(&app, request.headers()).await?;
    // Only worker creation is serialized; Stop/Delete must interrupt an in-flight AI call.
    drop(guard);
    let path = request
        .uri()
        .path()
        .strip_prefix("/api")
        .unwrap()
        .to_owned();
    if request.uri().query().is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Query parameters are not supported.",
        ));
    }
    let method = request.method().clone();
    let bytes = axum::body::to_bytes(request.into_body(), 8192)
        .await
        .map_err(|_| (StatusCode::PAYLOAD_TOO_LARGE, "Request is too large."))?;
    let response = worker
        .client
        .request(method, worker.url(&path))
        .header("content-type", "application/json")
        .body(bytes)
        .send()
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Worker request stopped. Reconnect or check your provider; no fallback was used.",
            )
        })?;
    let status = response.status();
    let content_type = response.headers().get(header::CONTENT_TYPE).cloned();
    let bytes = response
        .bytes()
        .await
        .map_err(|_| internal("Worker response failed"))?;
    let mut result = Response::new(Body::from(bytes));
    *result.status_mut() = status;
    if let Some(v) = content_type {
        result.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    Ok(result)
}
pub async fn page(State(app): State<Arc<App>>, request: Request) -> ApiResult<Response> {
    if crate::phones::is_phone(request.headers()) {
        crate::phones::authorize_cookie(&app, request.headers()).await?;
    } else if !app.local_mode {
        app.auth(request.headers()).await?;
    } else if !app.local_cookie_authorized(request.headers()) {
        return Err((StatusCode::UNAUTHORIZED, "Open the app launch URL."));
    }
    if !app.local_mode {
        worker(&app, request.headers()).await?;
    }
    let path = request.uri().path();
    if path == "/terminal/licenses.txt" {
        return Ok((
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            crate::third_party::text(),
        )
            .into_response());
    }
    let (kind, content): (&str, &[u8]) = match path {
        "/terminal/" => (
            "text/html; charset=utf-8",
            include_bytes!("ui/terminal.html"),
        ),
        "/terminal/terminal.js" => ("text/javascript", include_bytes!("ui/terminal.js")),
        "/terminal/terminal.css" => ("text/css", include_bytes!("ui/terminal.css")),
        "/terminal/xterm.js" => ("text/javascript", include_bytes!("ui/xterm/xterm.js")),
        "/terminal/xterm.css" => ("text/css", include_bytes!("ui/xterm/xterm.css")),
        "/terminal/addon-fit.js" => ("text/javascript", include_bytes!("ui/xterm/addon-fit.js")),
        _ => return Err((StatusCode::NOT_FOUND, "Terminal resource unavailable.")),
    };
    Ok(([(header::CONTENT_TYPE, kind)], content).into_response())
}
pub async fn websocket(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            if crate::phones::is_phone(&headers) {
                app.phone_config.as_ref().is_some_and(|c| c.origin == v)
            } else {
                app.accepts_origin(v)
            }
        })
    {
        return Err((StatusCode::FORBIDDEN, "Terminal origin rejected."));
    }
    let _guard = app.transition(&headers).await?;
    let worker = worker(&app, &headers).await?;
    let mut request = worker
        .url("/terminal/ws")
        .replacen("http", "ws", 1)
        .into_client_request()
        .map_err(internal)?;
    request
        .headers_mut()
        .insert("sec-websocket-protocol", "tty".parse().unwrap());
    request
        .headers_mut()
        .insert("x-joblane-worker", worker.token.parse().map_err(internal)?);
    // Bound startup while holding the owner lock.
    let (upstream, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let stream: Box<dyn WorkerIo> = {
            #[cfg(target_os = "linux")]
            if let Some(file) = &worker.control_socket {
                Box::new(
                    tokio::net::UnixStream::connect(crate::test_worker::socket_path(file)).await?,
                )
            } else {
                Box::new(
                    tokio::net::TcpStream::connect(
                        worker.endpoint.strip_prefix("http://").unwrap(),
                    )
                    .await?,
                )
            }
            #[cfg(not(target_os = "linux"))]
            {
                Box::new(
                    tokio::net::TcpStream::connect(
                        worker.endpoint.strip_prefix("http://").unwrap(),
                    )
                    .await?,
                )
            }
        };
        tokio_tungstenite::client_async(request, stream)
            .await
            .map_err(std::io::Error::other)
    })
    .await
    .map_err(|_| internal("Terminal connection timed out"))?
    .map_err(|_| internal("Terminal connection failed"))?;
    Ok(ws
        .protocols(["tty"])
        .max_message_size(8192)
        .max_frame_size(8192)
        .on_upgrade(move |socket| bridge(app, headers, socket, upstream, worker))
        .into_response())
}
trait WorkerIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> WorkerIo for T {}
async fn bridge(
    app: Arc<App>,
    headers: HeaderMap,
    mut socket: WebSocket,
    mut upstream: tokio_tungstenite::WebSocketStream<Box<dyn WorkerIo>>,
    _worker: Arc<TestWorker>,
) {
    let mut check = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            _=check.tick()=> { if app.auth(&headers).await.is_err() { break; } },
            message=socket.next()=> {
                if app.auth(&headers).await.is_err() { break; }
                let message=match message {
                    Some(Ok(Message::Text(v)))=>tungstenite::Message::Text(v.to_string().into()),
                    Some(Ok(Message::Binary(v)))=>tungstenite::Message::Binary(v),
                    Some(Ok(Message::Ping(v)))=>tungstenite::Message::Ping(v),
                    Some(Ok(Message::Pong(v)))=>tungstenite::Message::Pong(v),
                    _=>break,
                };
                if upstream.send(message).await.is_err() { break; }
            },
            message=upstream.next()=> {
                let message=match message {
                    Some(Ok(tungstenite::Message::Text(v)))=>Message::Text(v.to_string().into()),
                    Some(Ok(tungstenite::Message::Binary(v)))=>Message::Binary(v),
                    Some(Ok(tungstenite::Message::Ping(v)))=>Message::Ping(v),
                    Some(Ok(tungstenite::Message::Pong(v)))=>Message::Pong(v),
                    Some(Ok(tungstenite::Message::Frame(_)))=>continue,
                    _=>break,
                };
                if app.auth(&headers).await.is_err() || socket.send(message).await.is_err() { break; }
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
    let _ = upstream.close(None).await;
}
