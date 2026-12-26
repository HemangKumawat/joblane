use crate::{
    browser_install::Result,
    cdp::{self, Cdp},
};
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::{path::PathBuf, process::Stdio, sync::Arc};
use tokio::process::{Child, Command};
pub struct Page {
    pub cdp: Arc<Cdp>,
    pub session: String,
    child: Child,
    profile: PathBuf,
}
impl Page {
    pub async fn open(origin: &str, paths: Vec<String>, vendor: &str) -> Result<Self> {
        let executable = crate::browser_install::executable().await?;
        let profile = std::env::temp_dir().join(format!("joblane-profile-{}", crate::state::id()));
        crate::vault::private_dir(&profile)?;
        // std pipes are close-on-exec; pre_exec installs only Chrome's ends as fds 3/4.
        let (chrome_read, write) = std::io::pipe()?;
        let (read, chrome_write) = std::io::pipe()?;
        let mut command = Command::new(executable);
        command
            .args([
                "--headless=new",
                "--remote-debugging-pipe",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-component-extensions-with-background-pages",
                "--disable-extensions",
                "--disable-sync",
                "--disable-default-apps",
                "--disable-popup-blocking",
                "--disable-dev-shm-usage",
                "--window-size=1000,700",
                "about:blank",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        unsafe {
            command.pre_exec(move || {
                // Duplicate out of 3/4 before installing them: either source may itself be 3/4.
                let a = libc::fcntl(chrome_read.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10);
                let b = libc::fcntl(chrome_write.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10);
                if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(a);
                libc::close(b);
                Ok(())
            });
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
            for handle in [chrome_read.as_raw_handle(), chrome_write.as_raw_handle()] {
                if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                    == 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
            }
            command.arg(format!(
                "--remote-debugging-io-pipes={},{}",
                chrome_read.as_raw_handle() as usize,
                chrome_write.as_raw_handle() as usize
            ));
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                std::fs::remove_dir_all(&profile)?;
                return Err(error.into());
            }
        };
        drop(command);
        #[cfg(unix)]
        let (write, read) = (
            tokio::net::unix::pipe::Sender::from_owned_fd(write.into())?,
            tokio::net::unix::pipe::Receiver::from_owned_fd(read.into())?,
        );
        #[cfg(windows)]
        let (write, read) = {
            use std::os::windows::io::OwnedHandle;
            // Only Chrome inherits its ends; closing these parent copies makes EOF observable.
            drop(chrome_read);
            drop(chrome_write);
            (
                tokio::fs::File::from_std(std::fs::File::from(OwnedHandle::from(write))),
                tokio::fs::File::from_std(std::fs::File::from(OwnedHandle::from(read))),
            )
        };
        let cdp = Cdp::start(write, read, origin.into(), paths, vendor.into());
        let mut page = Self {
            cdp,
            session: String::new(),
            child,
            profile,
        };
        let result = async {
            page.cdp
                .call(
                    "",
                    "Browser.setDownloadBehavior",
                    json!({"behavior":"deny"}),
                )
                .await?;
            let targets = page.cdp.call("", "Target.getTargets", json!({})).await?;
            let target = targets["targetInfos"]
                .as_array()
                .and_then(|items| items.iter().find(|t| t["type"] == "page"))
                .ok_or("Browser did not open its initial page")?;
            let attached = page
                .cdp
                .call(
                    "",
                    "Target.attachToTarget",
                    json!({"targetId":target["targetId"],"flatten":true}),
                )
                .await?;
            page.session = attached["sessionId"]
                .as_str()
                .ok_or("No browser page")?
                .into();
            *page.cdp.session.lock().await = page.session.clone();
            for (method, params) in cdp::setup() {
                page.send(method, params).await?;
            }
            let tree = page.send("Page.getFrameTree", json!({})).await?;
            *page.cdp.main_frame.lock().await = tree["frameTree"]["frame"]["id"].clone();
            page.send(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":1000,"height":700,"deviceScaleFactor":1,"mobile":false}),
            )
            .await?;
            page.send(
                "Page.setInterceptFileChooserDialog",
                json!({"enabled":true}),
            )
            .await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        }
        .await;
        if let Err(e) = result {
            page.close().await?;
            return Err(e);
        }
        Ok(page)
    }
    pub async fn send(&self, method: &str, params: Value) -> Result<Value> {
        self.cdp.call(&self.session, method, params).await
    }
    pub async fn eval(&self, expression: &str) -> Result<Value> {
        let value = self
            .send(
                "Runtime.evaluate",
                json!({"expression":expression,"awaitPromise":true,"returnByValue":true}),
            )
            .await?;
        if !value["exceptionDetails"].is_null() {
            return Err("Page script failed".into());
        }
        Ok(value["result"]["value"].clone())
    }
    pub async fn wait(&self, expression: &str, seconds: u64) -> Result<()> {
        let end = tokio::time::Instant::now() + std::time::Duration::from_secs(seconds);
        loop {
            if self.eval(expression).await?.as_bool() == Some(true) {
                return Ok(());
            }
            if tokio::time::Instant::now() > end {
                return Err("Page wait timed out".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
    pub async fn navigate(&self, url: &str) -> Result<()> {
        self.send("Page.navigate", json!({"url":url})).await?;
        self.wait(
            "document.readyState !== 'loading' && !!document.querySelector('main')",
            8,
        )
        .await
    }
    pub async fn fill(&self, field: &str, value: &Value) -> Result<()> {
        self.eval(&format!(
            "(()=>{{const el=document.getElementById({});el.focus();el.value={};\
             el.dispatchEvent(new Event('input',{{bubbles:true}}));\
             el.dispatchEvent(new Event('change',{{bubbles:true}}));}})()",
            json!(field),
            value
        ))
        .await?;
        Ok(())
    }
    pub async fn click(&self, selector: &str) -> Result<()> {
        let point = self
            .eval(&format!(
                "(()=>{{const e=document.querySelector({});if(!e||e.disabled)throw Error('Unavailable');\
                 e.scrollIntoView({{block:'center'}});const r=e.getBoundingClientRect();\
                 return{{x:r.x+r.width/2,y:r.y+r.height/2}};}})()",
                json!(selector)
            ))
            .await?;
        self.input(&json!({"kind":"click","x":point["x"],"y":point["y"]}))
            .await
    }
    pub async fn input(&self, v: &Value) -> Result<()> {
        let kind = v["kind"].as_str().ok_or("Missing input")?;
        let allowed: &[&str] = match kind {
            "click" => &["kind", "x", "y"],
            "scroll" => &["kind", "x", "y", "deltaY"],
            "text" => &["kind", "text"],
            "key" => &["kind", "key", "shift"],
            _ => return Err("Invalid input".into()),
        };
        if !v
            .as_object()
            .ok_or("Invalid input")?
            .keys()
            .all(|k| allowed.contains(&k.as_str()))
        {
            return Err("Invalid input".into());
        }
        if kind == "click" || kind == "scroll" {
            let x = v["x"].as_f64().ok_or("Invalid x")?;
            let y = v["y"].as_f64().ok_or("Invalid y")?;
            if !(0.0..1000.0).contains(&x) || !(0.0..700.0).contains(&y) {
                return Err("Invalid coordinates".into());
            }
            if kind == "click" {
                for t in ["mousePressed", "mouseReleased"] {
                    self.send(
                        "Input.dispatchMouseEvent",
                        json!({"type":t,"x":x,"y":y,"button":"left","clickCount":1}),
                    )
                    .await?;
                }
            } else {
                let d = v["deltaY"].as_f64().ok_or("Invalid scroll")?;
                if d.abs() > 1200.0 {
                    return Err("Invalid scroll".into());
                }
                self.send(
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseWheel","x":x,"y":y,"deltaX":0,"deltaY":d}),
                )
                .await?;
            }
        } else if kind == "text" {
            let text = v["text"].as_str().ok_or("Invalid text")?;
            if text.chars().count() > 1000 {
                return Err("Text too long".into());
            }
            self.send("Input.insertText", json!({"text":text})).await?;
        } else {
            let key = v["key"].as_str().ok_or("Invalid key")?;
            let keys = [
                ("Tab", 9),
                ("Enter", 13),
                ("Backspace", 8),
                ("Delete", 46),
                ("ArrowLeft", 37),
                ("ArrowUp", 38),
                ("ArrowRight", 39),
                ("ArrowDown", 40),
                ("Home", 36),
                ("End", 35),
                (" ", 32),
                ("Escape", 27),
            ];
            let code = keys.iter().find(|k| k.0 == key).ok_or("Invalid key")?.1;
            for t in ["keyDown", "keyUp"] {
                let modifiers = if v["shift"] == true { 8 } else { 0 };
                let mut p = json!({
                    "type": t,
                    "key": key,
                    "windowsVirtualKeyCode": code,
                    "nativeVirtualKeyCode": code,
                    "modifiers": modifiers
                });
                if t == "keyDown" && [" ", "Enter"].contains(&key) {
                    p["text"] = json!(if key == "Enter" { "\r" } else { " " });
                    p["unmodifiedText"] = p["text"].clone();
                }
                self.send("Input.dispatchKeyEvent", p).await?;
            }
        }
        Ok(())
    }
    pub async fn screenshot(&self) -> Result<Value> {
        Ok(self
            .send(
                "Page.captureScreenshot",
                json!({"format":"png","captureBeyondViewport":true}),
            )
            .await?["data"]
            .clone())
    }
    pub async fn close(&mut self) -> Result<()> {
        let _ = self.cdp.call("", "Browser.close", json!({})).await;
        if tokio::time::timeout(std::time::Duration::from_secs(3), self.child.wait())
            .await
            .is_err()
        {
            self.child.kill().await?;
        }
        if self.profile.exists() {
            tokio::fs::remove_dir_all(&self.profile).await?;
        }
        Ok(())
    }
}
