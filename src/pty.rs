//! One bounded, memory-only terminal per worker; browser connections do not own its lifetime.
use axum::extract::ws::{Message, WebSocket};
use futures_util::StreamExt;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn Child + Send + Sync>,
    output: broadcast::Sender<Vec<u8>>,
    history: Arc<Mutex<std::collections::VecDeque<u8>>>,
}
impl Pty {
    pub fn spawn() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let pair = native_pty_system().openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let shell = std::env::var_os("JOBLANE_SHELL").unwrap_or_else(|| {
            if cfg!(windows) {
                "powershell.exe".into()
            } else {
                "/bin/bash".into()
            }
        });
        #[cfg(target_os = "linux")]
        let mut command = if std::env::var("JOBLANE_SANDBOX").as_deref() == Ok("1") {
            if !std::path::Path::new("/usr/bin/bwrap").is_file() {
                return Err("JOBLANE_SANDBOX=1 requires bubblewrap".into());
            }
            let mut command = CommandBuilder::new("/usr/bin/bwrap");
            // portable-pty already owns a fresh session/TTY; keep it for foreground Ctrl-C.
            command.args([
                "--unshare-all",
                "--share-net",
                "--die-with-parent",
                "--cap-drop",
                "ALL",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/bin",
                "/bin",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--ro-bind",
                "/etc",
                "/etc",
                "--ro-bind-try",
                "/run/systemd/resolve",
                "/run/systemd/resolve",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--bind",
            ]);
            let home = crate::runtime::home();
            command.arg(&home);
            command.arg(&home);
            command.arg("--chdir");
            command.arg(&home);
            command.arg(shell);
            command
        } else {
            CommandBuilder::new(shell)
        };
        #[cfg(not(target_os = "linux"))]
        let mut command = CommandBuilder::new(shell);
        #[cfg(windows)]
        command.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command", "if (Get-Module -ListAvailable PSReadLine) { Import-Module PSReadLine; Set-PSReadLineOption -HistorySaveStyle SaveNothing }"]);
        #[cfg(unix)]
        command.args(["--noprofile", "--norc", "-i"]);
        command.env_clear();
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "LANG",
        ]
        .into_iter()
        .chain(crate::runtime::WINDOWS_ENV)
        {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("TERM", "xterm-256color");
        // Official `npm install -g` CLI instructions land in the saved home's searched .npm, which
        // export/backup skip as reinstallable (npm puts shims in .npm/bin on Unix, .npm on Windows).
        command.env("NPM_CONFIG_PREFIX", crate::runtime::home().join(".npm"));
        command.env(
            "NPM_CONFIG_CACHE",
            crate::runtime::home().join(".npm/cache"),
        );
        command.env("HISTFILE", if cfg!(windows) { "NUL" } else { "/dev/null" });
        command.cwd(crate::runtime::home());
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let (output, _) = broadcast::channel(64);
        let send = output.clone();
        let history = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let replay = history.clone();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut history = replay.lock().unwrap();
                        history.extend(&buf[..n]);
                        while history.len() > 65536 {
                            history.pop_front();
                        }
                        let _ = send.send(buf[..n].to_vec());
                    }
                    // Unix PTYs return EIO after the slave closes.
                    Err(e) if cfg!(unix) && e.raw_os_error() == Some(5) => break,
                    Err(e) => {
                        eprintln!("Terminal read failed: {e}");
                        break;
                    }
                }
            }
            let _ = send.send(Vec::new());
        });
        Ok(Self {
            master: pair.master,
            writer: Arc::new(Mutex::new(writer)),
            child,
            output,
            history,
        })
    }
    pub fn exited(&mut self) -> std::io::Result<bool> {
        self.child.try_wait().map(|s| s.is_some())
    }
    pub fn stop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        if let Err(e) = self.child.kill() {
            eprintln!("Terminal stop: {e}");
        }
        if let Err(e) = self.child.wait() {
            eprintln!("Terminal reap: {e}");
        }
    }
    fn input(
        session: &Mutex<Self>,
        bytes: &[u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        match bytes.split_first() {
            Some((b'0', data)) => {
                // A full PTY input buffer must not lock out resize, exit checks or shutdown.
                let writer = session.lock().unwrap().writer.clone();
                let mut writer = writer.lock().unwrap();
                writer.write_all(data)?;
                writer.flush()?;
            }
            Some((b'1', data)) => {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Size {
                    columns: u16,
                    rows: u16,
                }
                let size: Size = serde_json::from_slice(data)?;
                if !(2..=500).contains(&size.columns) || !(2..=300).contains(&size.rows) {
                    return Err("Invalid terminal size".into());
                }
                session.lock().unwrap().master.resize(PtySize {
                    cols: size.columns,
                    rows: size.rows,
                    pixel_width: 0,
                    pixel_height: 0,
                })?;
            }
            _ => return Err("Invalid terminal message".into()),
        }
        Ok(())
    }
}
impl Drop for Pty {
    fn drop(&mut self) {
        self.stop();
    }
}

pub async fn bridge(mut socket: WebSocket, pty: Arc<Mutex<Pty>>) {
    let (mut output, replay) = {
        let pty = pty.lock().unwrap();
        let history = pty.history.lock().unwrap();
        (
            pty.output.subscribe(),
            history.iter().copied().collect::<Vec<u8>>(),
        )
    };
    if !replay.is_empty() {
        // Tagged so the page does not answer terminal queries that were already answered.
        let mut frame = vec![b'2'];
        frame.extend(replay);
        if socket.send(Message::Binary(frame.into())).await.is_err() {
            return;
        }
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if !matches!(pty.lock().unwrap().exited(), Ok(false)) { break; }
            },
            message = socket.next() => {
                let bytes = match message {
                    Some(Ok(Message::Binary(v))) => v.to_vec(),
                    Some(Ok(Message::Text(v))) => v.as_bytes().to_vec(),
                    Some(Ok(Message::Ping(v))) => { if socket.send(Message::Pong(v)).await.is_err() { break; } continue; },
                    Some(Ok(Message::Pong(_))) => continue,
                    _ => break,
                };
                let session = pty.clone();
                if !matches!(tokio::task::spawn_blocking(move || Pty::input(&session, &bytes)).await, Ok(Ok(()))) { break; }
            },
            bytes = output.recv() => {
                // A lagging viewer skips dropped chunks but stays connected, so Ctrl-C still reaches the shell.
                let bytes = match bytes { Ok(bytes) => bytes, Err(broadcast::error::RecvError::Lagged(_)) => continue, Err(_) => break };
                if bytes.is_empty() { break; }
                let mut frame = vec![b'0']; frame.extend(bytes);
                if socket.send(Message::Binary(frame.into())).await.is_err() { break; }
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}
