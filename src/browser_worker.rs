use crate::{browser_install::Result, browser_page::Page};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::{Duration, Instant},
};
const DOM: &str = include_str!("browser_dom.js");
const UNCONFIRMED: &str = "The form may have accepted the submission. Do not retry automatically; inspect it in the native browser.";
fn stamp() -> String {
    unsafe {
        let t = crate::state::now() as libc::time_t;
        let mut tm = std::mem::zeroed();
        #[cfg(unix)]
        libc::gmtime_r(&t, &mut tm);
        #[cfg(windows)]
        libc::gmtime_s(&mut tm, &t);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}
struct Run {
    page: Page,
    config: Value,
    application: Value,
    status: String,
    history: Vec<Value>,
    view: Option<String>,
    touch: Instant,
    expires: Instant,
    gate: String,
    probed: Value,
    started: String,
    solved: bool,
    closed: bool,
}
impl Run {
    fn state(&mut self, status: &str, reason: &str, extra: Value, image: Value) {
        self.status = status.into();
        self.history
            .push(json!({"status":status,"reason":reason,"at":stamp()}));
        let mut state = json!({"status":status,"reason":reason,"history":self.history.iter().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>()});
        if let Some(extra) = extra.as_object() {
            for (k, v) in extra {
                state[k] = v.clone();
            }
        }
        println!(
            "{}",
            json!({"event":"state","state":state,"screenshot":image})
        );
    }
    async fn dom(&self, method: &str, args: &str) -> Result<Value> {
        self.page.eval(&format!("{DOM}.{method}({args})")).await
    }
    async fn detect(&self) -> Result<Value> {
        self.dom("detect", "").await
    }
    async fn stop_stream(&mut self) -> Result<()> {
        self.view = None;
        self.page.cdp.frame.lock().await.0 = None;
        self.page.send("Page.stopScreencast", json!({})).await?;
        Ok(())
    }
    async fn pause(&mut self, reason: &str) -> Result<()> {
        let blocked = self.page.cdp.blocked.lock().await.is_some();
        if blocked {
            self.stop_stream().await?;
        }
        self.state("paused", reason, json!({"blocked":blocked}), Value::Null);
        Ok(())
    }
    async fn close(&mut self) -> Result<()> {
        self.closed = true;
        self.view = None;
        self.page.close().await
    }
    async fn validate(&self, hash: &Value) -> Result<Value> {
        self.dom("validate", &format!("{},{}", self.application, hash))
            .await
    }
    async fn finish(&mut self, authorized: bool) -> Result<()> {
        if self.page.cdp.submitted.load(Ordering::Acquire)
            || self.page.cdp.blocked.lock().await.is_some()
            || !(self.status == "running" || authorized && self.status == "review")
        {
            return Err("Not resumable".into());
        }
        if !self.detect().await?.is_null() {
            self.pause("The human check is still present. Solve it, then choose Resume.")
                .await?;
            return Err("Check required".into());
        }
        self.stop_stream().await?;
        if !self.application.is_null() && !authorized {
            match self.validate(&self.application["hash"]).await {
                Ok(filled) => {
                    let reason = "Form filled. Review the exact CV, letter and answers, then Approve and press Send.";
                    self.state("review", reason, json!({"filled":filled}), Value::Null);
                }
                Err(_) => {
                    let reason = "The form no longer matches your saved documents and answers. Choose Save edits and check again to refill it.";
                    self.state("failed", reason, json!({}), Value::Null);
                    self.close().await?;
                }
            }
            return Ok(());
        }
        // Durable gateway attempt precedes this command; once latched, never click again.
        if !self.application.is_null() {
            self.validate(&self.application["hash"]).await?;
        }
        self.page.cdp.submitted.store(true, Ordering::Release);
        self.state(
            "submitting",
            "Submitting the owned form once.",
            json!({}),
            Value::Null,
        );
        let submitted = async {
            self.page.click("#submit").await?;
            self.page
                .wait("!!document.querySelector('[data-confirmation]')", 5)
                .await
        }
        .await;
        if submitted.is_err() {
            self.state("submitted-unconfirmed", UNCONFIRMED, json!({}), Value::Null);
            return self.close().await;
        }
        let image = self.page.screenshot().await.unwrap_or(Value::Null);
        let path = if self.application.is_null() {
            "/submit".to_owned()
        } else {
            format!("/ats/submit/{}", self.application["kind"].as_str().unwrap())
        };
        let mut extra = json!({"receipt": {
            "started_at": self.started,
            "finished_at": stamp(),
            "page": format!("{}{path}", self.config["origin"].as_str().unwrap()),
            "solved_by_person": self.solved,
            "submission_count": self.page.cdp.submissions.load(Ordering::Acquire),
            "confirmation": "Application received"
        }});
        if !self.application.is_null() {
            extra["approved_hash"] = self.application["hash"].clone();
            extra["job_url"] = self.application["job_url"].clone();
            extra["cv_hash"] = self.application["cv_hash"].clone();
        }
        if image.is_null() {
            extra["evidence_error"] = json!("Could not capture the confirmation screenshot.");
        }
        self.state(
            "completed",
            "The owned test form confirmed receipt.",
            extra,
            image,
        );
        self.close().await
    }
    async fn command(&mut self, c: &Value) -> Result<Value> {
        let op = c["op"].as_str().unwrap_or("");
        if op == "cancel" {
            self.state(
                "cancelled",
                "Run cancelled by its owner.",
                json!({}),
                Value::Null,
            );
            self.close().await?;
            return Ok(json!({"ok":true}));
        }
        if !self.application.is_null() && ["send", "validate", "preview"].contains(&op) {
            if self.status != "review"
                || self.closed
                || self.page.cdp.blocked.lock().await.is_some()
            {
                return Err("No reviewable form".into());
            }
            if !self.detect().await?.is_null() {
                self.pause("The human check expired. Complete it, Resume, then review again.")
                    .await?;
                return Err("Check required".into());
            }
            if op == "preview" {
                return Ok(json!({"image":self.page.screenshot().await?}));
            }
            let checked = self.validate(&c["hash"]).await?;
            if op == "send" {
                self.finish(true).await?;
            }
            return Ok(checked);
        }
        if c["page"] != self.config["page"] && op != "disconnect" {
            return Err("Wrong page".into());
        }
        if op == "connect" {
            if self.status != "paused"
                || self.page.cdp.blocked.lock().await.is_some()
                || self.closed
                || self.view.is_some() && self.touch.elapsed() < Duration::from_millis(3500)
            {
                return Err("Not viewable".into());
            }
            self.view = c["view"].as_str().map(str::to_owned);
            self.touch = Instant::now();
            self.page.send("Page.bringToFront", json!({})).await?;
            self.page.send("Page.startScreencast",json!({"format":"jpeg","quality":75,"maxWidth":1000,"maxHeight":700,"everyNthFrame":1})).await?;
            return Ok(json!({"view":self.view,"width":1000,"height":700}));
        }
        if op == "disconnect" {
            if c["view"].as_str().is_some() && c["view"].as_str() != self.view.as_deref() {
                return Err("Wrong viewer".into());
            }
            let attached = self.view.is_some();
            self.stop_stream().await?;
            if attached && self.status == "paused" {
                self.pause("Viewer disconnected. Reconnect to the same page, then choose Resume.")
                    .await?;
            }
            return Ok(json!({"ok":true}));
        }
        if self.view.is_none()
            || c["view"].as_str() != self.view.as_deref()
            || self.touch.elapsed() > Duration::from_millis(3500)
            || self.status != "paused"
            || self.page.cdp.blocked.lock().await.is_some()
            || self.closed
        {
            return Err("Viewer unavailable".into());
        }
        self.touch = Instant::now();
        match op {
            "frame" => {
                let frame = self.page.cdp.frame.lock().await;
                Ok(json!({"frame":frame.0,"seq":frame.1,"width":1000,"height":700}))
            }
            "input" => {
                self.page.input(&c["input"]).await?;
                Ok(json!({"ok":true}))
            }
            "resume" => {
                if !self.detect().await?.is_null() {
                    self.pause("The human check is still present or failed. Solve it, then Resume; or use the manual pack.").await?;
                    return Err("Check uncleared".into());
                }
                self.solved = true;
                self.state(
                    "running",
                    "Human check cleared; continuing the owned form.",
                    json!({}),
                    Value::Null,
                );
                self.finish(false).await?;
                Ok(json!({"ok":true}))
            }
            _ => Err("Unknown operation".into()),
        }
    }
    async fn tick(&mut self) -> Result<()> {
        let blocked = *self.page.cdp.blocked.lock().await;
        if let Some(reason) = blocked
            && (self.status != "paused" || self.view.is_some() || self.gate != reason)
        {
            self.gate = reason.into();
            self.pause(reason).await?;
        }
        if Instant::now() > self.expires {
            self.state("expired","The 10-minute human-check window expired. Download the pack or start a fresh test run.",json!({}),Value::Null);
            return self.close().await;
        }
        if self.status == "paused"
            && self.page.cdp.blocked.lock().await.is_none()
            && !self.gate.is_empty()
        {
            let cleared = self.detect().await?.is_null();
            let frames: std::collections::BTreeSet<_> = self
                .page
                .cdp
                .frames
                .lock()
                .await
                .values()
                .filter_map(|s| reqwest::Url::parse(s).ok())
                .map(|u| u.origin().ascii_serialization())
                .filter(|s| s.starts_with("https:"))
                .collect();
            let next = json!([cleared, frames]);
            if next != self.probed {
                self.probed = next;
                let reason = if cleared {
                    "Check cleared. Choose Resume to continue.".to_owned()
                } else {
                    self.gate.clone()
                };
                self.state(
                    "paused",
                    &reason,
                    json!({"check_cleared":cleared,"check_frames":frames}),
                    Value::Null,
                );
            }
        }
        if self.view.is_some() && self.touch.elapsed() > Duration::from_millis(3500) {
            self.stop_stream().await?;
            self.pause("Viewer disconnected. Reconnect to the same page, then choose Resume.")
                .await?;
        }
        Ok(())
    }
}
pub async fn run() -> Result<()> {
    let config: Value = serde_json::from_str(
        &std::env::args()
            .nth(2)
            .ok_or("Missing browser configuration")?,
    )?;
    let origin = config["origin"].as_str().ok_or("Missing origin")?;
    let url = reqwest::Url::parse(origin)?;
    if url.host_str() != Some("127.0.0.1")
        || url.scheme() != "http"
        || url.port().unwrap_or(0) < 9999
    {
        return Err("Only loopback fixtures".into());
    }
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let application = if config["scenario"] == "application" {
        serde_json::from_str::<Value>(&lines.next_line().await?.ok_or("Initialization closed")?)?["application"].clone()
    } else {
        Value::Null
    };
    let scenario = config["scenario"].as_str().unwrap_or("");
    let kind = application["kind"].as_str().unwrap_or("");
    let path = if application.is_null() {
        format!("/fixture/{scenario}")
    } else {
        format!("/ats/form/{kind}")
    };
    let paths = if application.is_null() {
        vec![path.clone(), "/submit".into(), "/aux".into()]
    } else {
        vec![
            path.clone(),
            format!("/ats/submit/{kind}"),
            "/ats-form.js".into(),
        ]
    };
    let vendor = if kind == "personio" {
        "turnstile"
    } else {
        scenario.strip_prefix("vendor-").unwrap_or("")
    };
    // Registered before Chrome starts, so SIGTERM during setup still removes the profile.
    let signal = crate::runtime::terminate()?;
    tokio::pin!(signal);
    let page = Page::open(origin, paths, vendor).await?;
    let mut run = Run {
        page,
        config: config.clone(),
        application,
        status: "starting".into(),
        history: Vec::new(),
        view: None,
        touch: Instant::now(),
        expires: Instant::now() + Duration::from_secs(600),
        gate: String::new(),
        probed: Value::Null,
        started: stamp(),
        solved: false,
        closed: false,
    };
    let result = async {
        let job = config["job"].as_str().unwrap_or("");
        run.page
            .navigate(&format!("{origin}{path}?run={job}"))
            .await?;
        if !run.application.is_null() {
            run.dom("prepare", &run.application.to_string()).await?;
            run.page.click("#ready").await?;
        } else {
            for (field, value) in [("name", "Alex Example"), ("email", "alex@example.invalid")] {
                if !run.detect().await?.is_null() {
                    break;
                }
                run.page.fill(field, &json!(value)).await?;
            }
        }
        if scenario == "second-tab" {
            let aux = json!({"url": format!("{origin}/aux")});
            run.page.cdp.call("", "Target.createTarget", aux).await?;
            println!(
                "{}",
                json!({"event":"state","state":{"second_page_open":true}})
            );
        }
        let targets = run
            .page
            .cdp
            .call("", "Target.getTargets", json!({}))
            .await?;
        for t in targets["targetInfos"].as_array().ok_or("No targets")? {
            let id = t["targetId"].as_str().unwrap_or("").to_string();
            run.page.cdp.known.lock().await.insert(id);
        }
        run.page.cdp.monitor.store(true, Ordering::Release);
        // Any subsequent page is an unexpected popup and is closed before running its script.
        let pages = json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": true,
            "flatten": true,
            "filter": [{"type": "page", "exclude": false}, {"exclude": true}]
        });
        run.page.cdp.call("", "Target.setAutoAttach", pages).await?;
        let blocked = *run.page.cdp.blocked.lock().await;
        if let Some(reason) = blocked {
            run.pause(reason).await?;
        } else if let Some(gate) = run.detect().await?.as_str() {
            run.gate = format!("{gate} needs you. Complete it on this page, then choose Resume.");
            let reason = run.gate.clone();
            let extra = json!({"pause_at":stamp(),"check_cleared":false,"check_frames":[]});
            run.state("paused", &reason, extra, Value::Null);
        } else {
            let reason = "No human check found. Completing the owned fixture.";
            run.state("running", reason, json!({}), Value::Null);
            run.finish(false).await?;
        }
        let mut timer = tokio::time::interval(Duration::from_millis(500));
        while !run.closed {
            tokio::select! {
                line = lines.next_line() => {
                    let Some(line) = line? else { break };
                    let c: Value = serde_json::from_str(&line)?;
                    let response = match run.command(&c).await {
                        Ok(result) => json!({"reply":c["id"],"ok":true,"result":result}),
                        Err(e) => {
                            eprintln!("Browser operation: {e}");
                            let submitted = run.page.cdp.submitted.load(Ordering::Acquire);
                            let not_sent = c["op"] == "send" && !submitted;
                            json!({"reply":c["id"],"ok":false,"not_sent":not_sent})
                        }
                    };
                    println!("{response}");
                }
                _ = timer.tick() => run.tick().await?,
                _ = &mut signal => break,
                _ = tokio::signal::ctrl_c() => break,
            }
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let terminal = [
        "completed",
        "cancelled",
        "failed",
        "submitted-unconfirmed",
        "expired",
    ];
    if let Err(e) = &result {
        eprintln!("Browser worker failed: {e}");
        // A cleanup error after a final state must not replace it or suggest a duplicate Send.
        if !terminal.contains(&run.status.as_str()) {
            if run.page.cdp.submitted.load(Ordering::Acquire) {
                run.state("submitted-unconfirmed", UNCONFIRMED, json!({}), Value::Null);
            } else {
                let reason = "Browser could not complete the owned fixture. Use the manual pack.";
                run.state("failed", reason, json!({}), Value::Null);
            }
        }
    }
    run.close().await?;
    result
}
