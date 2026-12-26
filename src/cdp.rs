//! Chrome's native NUL-delimited pipe: no TCP debug listener, generated protocol or Node.
use crate::browser_install::Result;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, oneshot},
};
#[cfg(unix)]
pub type Writer = tokio::net::unix::pipe::Sender;
#[cfg(windows)]
pub type Writer = tokio::fs::File;
#[cfg(unix)]
pub type Reader = tokio::net::unix::pipe::Receiver;
#[cfg(windows)]
pub type Reader = tokio::fs::File;
pub struct Cdp {
    write: Mutex<Writer>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next: AtomicU64,
    pub submitted: AtomicBool,
    pub monitor: AtomicBool,
    pub known: Mutex<std::collections::HashSet<String>>,
    pub blocked: Mutex<Option<&'static str>>,
    pub frame: Mutex<(Option<String>, u64)>,
    pub frames: Mutex<HashMap<String, String>>,
    pub session: Mutex<String>,
    pub main_frame: Mutex<Value>,
    origin: String,
    paths: Vec<String>,
    vendor: String,
    pub submissions: AtomicU64,
}
impl Cdp {
    pub fn start(
        write: Writer,
        read: Reader,
        origin: String,
        paths: Vec<String>,
        vendor: String,
    ) -> Arc<Self> {
        let this = Arc::new(Self {
            write: Mutex::new(write),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            submitted: AtomicBool::new(false),
            monitor: AtomicBool::new(false),
            known: Mutex::new(std::collections::HashSet::new()),
            blocked: Mutex::new(None),
            frame: Mutex::new((None, 0)),
            frames: Mutex::new(HashMap::new()),
            session: Mutex::new(String::new()),
            main_frame: Mutex::new(Value::Null),
            origin,
            paths,
            vendor,
            submissions: AtomicU64::new(0),
        });
        let task = this.clone();
        tokio::spawn(async move {
            let mut read = BufReader::new(read);
            loop {
                let mut bytes = Vec::new();
                match read.read_until(0, &mut bytes).await {
                    Ok(0) | Err(_) => break,
                    _ => {}
                }
                let Ok(value) = serde_json::from_slice::<Value>(&bytes[..bytes.len() - 1]) else {
                    break;
                };
                if let Some(id) = value["id"].as_u64() {
                    if let Some(tx) = task.pending.lock().await.remove(&id) {
                        let _ = tx.send(value);
                    }
                } else if let Err(error) = task.event(value).await {
                    eprintln!("Browser event failed: {error}");
                    break;
                }
            }
            task.pending.lock().await.clear();
        });
        this
    }
    async fn write(&self, id: u64, session: &str, method: &str, params: Value) -> Result<()> {
        let mut value = json!({"id":id,"method":method,"params":params});
        if !session.is_empty() {
            value["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&value)?;
        bytes.push(0);
        self.write.lock().await.write_all(&bytes).await?;
        Ok(())
    }
    async fn fire(&self, session: &str, method: &str, params: Value) -> Result<()> {
        self.write(
            self.next.fetch_add(1, Ordering::Relaxed),
            session,
            method,
            params,
        )
        .await
    }
    pub async fn call(&self, session: &str, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let result = async {
            self.write(id, session, method, params).await?;
            let value = tokio::time::timeout(std::time::Duration::from_secs(10), rx).await??;
            if !value["error"].is_null() {
                return Err(format!("CDP {method}: {}", value["error"]).into());
            }
            Ok(value["result"].clone())
        }
        .await;
        self.pending.lock().await.remove(&id);
        result
    }
    async fn event(&self, event: Value) -> Result<()> {
        let p = &event["params"];
        let session = event["sessionId"].as_str().unwrap_or("");
        match event["method"].as_str().unwrap_or("") {
            "Runtime.bindingCalled" if p["name"] == "__joblaneBlocked" => {
                *self.blocked.lock().await = Some(BLOCKED);
            }
            "Fetch.requestPaused" => {
                let url = p["request"]["url"].as_str().unwrap_or("");
                let top = session == *self.session.lock().await
                    && p["resourceType"] == "Document"
                    && p["frameId"] == *self.main_frame.lock().await;
                let parsed = reqwest::Url::parse(url).ok();
                let submit = parsed.as_ref().is_some_and(submit_path);
                let allowed = parsed.is_some_and(|u| {
                    let host = u.host_str().unwrap_or("");
                    let vendor = match self.vendor.as_str() {
                        "recaptcha" => ["www.google.com", "www.gstatic.com", "fonts.gstatic.com"]
                            .contains(&host),
                        "hcaptcha" => host == "hcaptcha.com" || host.ends_with(".hcaptcha.com"),
                        "turnstile" => host == "challenges.cloudflare.com",
                        _ => false,
                    };
                    self.own(&u, top) || u.scheme() == "https" && vendor && !top
                });
                let icon = !top && url == format!("{}/favicon.ico", self.origin);
                if !allowed && !icon {
                    *self.blocked.lock().await = Some(BLOCKED);
                }
                // The ATS fixture submits with fetch(), not a top-level form POST.
                if allowed && submit && p["request"]["method"] == "POST" {
                    self.submissions.fetch_add(1, Ordering::Relaxed);
                }
                self.fire(
                    session,
                    if allowed {
                        "Fetch.continueRequest"
                    } else {
                        "Fetch.failRequest"
                    },
                    if allowed {
                        json!({"requestId":p["requestId"]})
                    } else {
                        json!({"requestId":p["requestId"],"errorReason":"BlockedByClient"})
                    },
                )
                .await?;
            }
            "Page.screencastFrame" => {
                let mut frame = self.frame.lock().await;
                frame.0 = p["data"].as_str().map(str::to_owned);
                frame.1 += 1;
                self.fire(
                    session,
                    "Page.screencastFrameAck",
                    json!({"sessionId":p["sessionId"]}),
                )
                .await?;
            }
            "Page.frameNavigated" | "Page.navigatedWithinDocument" => {
                let id = if p["frame"].is_object() {
                    &p["frame"]["id"]
                } else {
                    &p["frameId"]
                };
                let url = p["frame"]["url"]
                    .as_str()
                    .or(p["url"].as_str())
                    .unwrap_or("");
                if p["frame"].is_object() {
                    self.frames.lock().await.insert(id.to_string(), url.into());
                }
                // History, fragment and about:blank navigations make no request for Fetch to gate.
                if session == *self.session.lock().await
                    && *id == *self.main_frame.lock().await
                    && !reqwest::Url::parse(url).is_ok_and(|u| self.own(&u, true))
                {
                    *self.blocked.lock().await = Some(
                        "Unexpected navigation. Remote control stopped; use the native browser fallback.",
                    );
                }
            }
            // Fetch never sees WebSocket handshakes and setBlockedURLs does not stop them.
            "Network.webSocketCreated" => {
                *self.blocked.lock().await = Some(BLOCKED);
            }
            "Page.frameDetached" => {
                // A renderer swap preserves the cross-origin frame and its URL.
                if p["reason"] != "swap" {
                    self.frames.lock().await.remove(&p["frameId"].to_string());
                }
            }
            "Target.attachedToTarget" => {
                let child = p["sessionId"].as_str().unwrap_or("");
                if p["targetInfo"]["type"] == "page"
                    && (!self.monitor.load(Ordering::Acquire)
                        || self
                            .known
                            .lock()
                            .await
                            .contains(p["targetInfo"]["targetId"].as_str().unwrap_or("")))
                {
                    self.fire(child, "Runtime.runIfWaitingForDebugger", json!({}))
                        .await?;
                } else if p["targetInfo"]["type"] == "page"
                    || p["targetInfo"]["type"] == "service_worker"
                {
                    *self.blocked.lock().await = Some(
                        "Unexpected popup blocked. The extra page was not shared. Use the native browser fallback.",
                    );
                    self.fire(
                        "",
                        "Target.closeTarget",
                        json!({"targetId":p["targetInfo"]["targetId"]}),
                    )
                    .await?;
                } else {
                    for (method, params) in setup() {
                        self.fire(child, method, params).await?;
                    }
                    self.fire(child, "Runtime.runIfWaitingForDebugger", json!({}))
                        .await?;
                }
            }
            "Page.javascriptDialogOpening" | "Page.fileChooserOpened" => {
                *self.blocked.lock().await =
                    Some("Unexpected browser dialog. Use the native browser fallback.");
                self.fire(
                    session,
                    "Page.handleJavaScriptDialog",
                    json!({"accept":false}),
                )
                .await?;
            }
            _ => {}
        }
        Ok(())
    }
    fn own(&self, u: &reqwest::Url, top: bool) -> bool {
        let submit = submit_path(u);
        u.origin().ascii_serialization() == self.origin
            && self.paths.iter().any(|p| p == u.path())
            && (!top || self.paths.first().is_some_and(|p| p == u.path()) || submit)
            && (!submit || self.submitted.load(Ordering::Acquire))
    }
}
const BLOCKED: &str = "Unexpected destination blocked. Use the manual pack and native browser.";
fn submit_path(u: &reqwest::Url) -> bool {
    u.path() == "/submit" || u.path().starts_with("/ats/submit/")
}
pub fn setup() -> Vec<(&'static str, Value)> {
    vec![
        ("Page.enable", json!({})),
        ("Runtime.enable", json!({})),
        ("Runtime.addBinding", json!({"name":"__joblaneBlocked"})),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":include_str!("browser_guard.js")}),
        ),
        (
            "Runtime.evaluate",
            json!({"expression":include_str!("browser_guard.js")}),
        ),
        ("Network.enable", json!({})),
        ("Network.setBypassServiceWorker", json!({"bypass":true})),
        (
            "Network.setBlockedURLs",
            json!({"urls":["ws://*","wss://*"]}),
        ),
        ("Fetch.enable", json!({"patterns":[{"urlPattern":"*"}]})),
        (
            "Target.setAutoAttach",
            json!({"autoAttach":true,"waitForDebuggerOnStart":true,"flatten":true}),
        ),
    ]
}
