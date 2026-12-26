// Local worker plus Linux-only synthetic bubblewrap fixtures. No remote host-shell fallback.
use crate::state::ApiResult;
#[cfg(target_os = "linux")]
use crate::state::id;
#[cfg(target_os = "linux")]
use crate::state::internal;
use axum::http::StatusCode;

#[cfg(target_os = "linux")]
use std::os::{
    fd::AsRawFd,
    unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
};
#[cfg(target_os = "linux")]
use std::process::Stdio;
use std::{path::PathBuf, sync::Arc};
use tokio::{process::Child, sync::Mutex, time::Duration};
#[cfg(target_os = "linux")]
use tokio::{process::Command, time::sleep};

pub struct TestWorker {
    pub runtime: PathBuf,
    pub client: reqwest::Client,
    pub child: Mutex<Child>,
    pub endpoint: String,
    pub token: String,
    #[cfg(target_os = "linux")]
    pub(crate) control_socket: Option<std::fs::File>,
}
#[cfg(target_os = "linux")]
pub(crate) fn pin_socket(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    // Pin the inode before connecting: a worker may replace its writable socket path with a
    // symlink. Following that path on the gateway would cross the user's isolation boundary.
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::other(
            "Worker endpoint must be an owned socket",
        ));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.file_type().is_socket()
        || file.metadata()?.uid() != unsafe { libc::geteuid() }
    {
        return Err(std::io::Error::other(
            "Worker endpoint must be a socket, not a symlink",
        ));
    }
    Ok(file)
}
#[cfg(target_os = "linux")]
pub(crate) fn socket_path(file: &std::fs::File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}
pub fn data_path(app: &crate::state::App, user: &str) -> PathBuf {
    if app.local_mode {
        return app.data_dir.join("workers").join(user);
    }
    let instance = crate::applications::hash(app.data_dir.as_os_str().as_encoded_bytes());
    crate::runtime::home()
        .join(".local/share/joblane-test-workers")
        .join(&instance[..16])
        .join(user)
}
impl TestWorker {
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.endpoint)
    }
    pub async fn spawn(app: &crate::state::App, user: &str) -> ApiResult<Arc<Self>> {
        if app.local_mode {
            return crate::local_worker::spawn(app, user).await;
        }
        Self::sandbox(app, user).await
    }
    #[cfg(not(target_os = "linux"))]
    async fn sandbox(_app: &crate::state::App, _user: &str) -> ApiResult<Arc<Self>> {
        Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Multi-account terminals are Linux-only synthetic fixtures.",
        ))
    }
    #[cfg(target_os = "linux")]
    async fn sandbox(app: &crate::state::App, user: &str) -> ApiResult<Arc<Self>> {
        if std::env::var("JOBLANE_TEST_TERMINAL").as_deref() != Ok("1")
            || !["demo_a", "demo_b"].contains(&user)
        {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "Terminal and AI keys are available in local mode; multi-account terminals stay test-only.",
            ));
        }
        let runtime = std::env::temp_dir().join(format!("jl-{}", id()));
        std::fs::create_dir(&runtime).map_err(internal)?;
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700))
            .map_err(internal)?;
        let data = data_path(app, user);
        let worker_key = app.secrets_dir.join(format!("worker-{user}.key"));
        crate::vault::key(&worker_key).map_err(internal)?;
        std::fs::create_dir_all(&data).map_err(internal)?;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
            .map_err(internal)?;
        let home = data.join("home");
        // The sandbox can replace this entry between runs (/data is writable). Never follow,
        // write through or bind a link it planted: drop anything but a real directory.
        if std::fs::symlink_metadata(&home).is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(&home).map_err(internal)?;
        }
        if let Err(e) = std::fs::create_dir(&home)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(internal(e));
        }
        crate::terminal_context::rules(&home).map_err(internal)?;
        std::fs::write(
            runtime.join("passwd"),
            format!("{user}:x:1000:1000:Test user:/home/test:/bin/bash\n"),
        )
        .map_err(internal)?;
        let binary = std::env::current_exe().map_err(internal)?;
        let mut child = Command::new("/usr/bin/bwrap")
            .args([
                "--unshare-all",
                "--hostname",
                "joblane-test",
                "--die-with-parent",
                "--new-session",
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
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--dir",
                "/etc",
                "--ro-bind",
            ])
            .arg(runtime.join("passwd"))
            .arg("/etc/passwd")
            .args(["--bind"])
            .arg(&runtime)
            .arg("/run/ipc")
            .args(["--bind"])
            .arg(&data)
            .arg("/data")
            .args(["--bind"])
            .arg(&home)
            .arg("/home/test")
            .args(["--ro-bind"])
            .arg(binary)
            .arg("/worker")
            .args(["--ro-bind"])
            .arg(&worker_key)
            .arg("/run/worker.key")
            .args(["--chdir", "/home/test", "/worker", "--test-worker"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/home/test")
            .env("USER", user)
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color")
            .env("HISTFILE", "/dev/null")
            .env("JOBLANE_WORKER_KEY_FILE", "/run/worker.key")
            .env("TOKIO_WORKER_THREADS", "2")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            // A user shell can inspect its own /proc tree. Do not hand the sandbox a host-log FD.
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(internal)?;
        // No cross-account map lock is held while a worker starts. Startup has one deadline.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if runtime.join("control.sock").exists() {
                let control_socket = pin_socket(&runtime.join("control.sock")).map_err(internal)?;
                let client = reqwest::Client::builder()
                    .unix_socket(socket_path(&control_socket))
                    .timeout(Duration::from_secs(30))
                    .build()
                    .map_err(internal)?;
                let ready =
                    tokio::time::timeout_at(deadline, client.get("http://worker/keys").send());
                if let Ok(Ok(_)) = ready.await {
                    return Ok(Arc::new(Self {
                        runtime,
                        client,
                        child: Mutex::new(child),
                        control_socket: Some(control_socket),
                        endpoint: "http://worker".into(),
                        token: String::new(),
                    }));
                }
            }
            if let Some(status) = child.try_wait().map_err(internal)? {
                eprintln!("TEST worker startup exited: {status}; no host fallback attempted.");
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let _ = child.kill().await;
        if let Err(e) = std::fs::remove_dir_all(&runtime) {
            eprintln!("Owned worker socket cleanup failed: {e}");
        }
        Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Isolated TEST worker failed to start; no host-shell fallback. Check the operator log.",
        ))
    }
    pub async fn stop(&self) {
        let mut child = self.child.lock().await;
        // Closing the owned parent's pipe lets Rust stop and reap its PTY shell.
        drop(child.stdin.take());
        if tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await
            .is_err()
            && let Err(e) = child.kill().await
            && e.kind() != std::io::ErrorKind::InvalidInput
        {
            eprintln!("Test worker stop failed: {e}");
        }
        if let Err(e) = child.wait().await {
            eprintln!("Test worker wait failed: {e}");
        }
        if let Err(e) = std::fs::remove_dir_all(&self.runtime) {
            eprintln!("Owned worker socket cleanup failed: {e}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_replaced_socket_cannot_redirect_gateway_to_another_user() {
        let dir = std::env::temp_dir().join(format!("jl-pin-{}", id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("control.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let pinned = pin_socket(&path).unwrap();
        let foreign = dir.join("foreign.sock");
        let _foreign_listener = tokio::net::UnixListener::bind(&foreign).unwrap();
        std::fs::rename(&path, dir.join("original.sock")).unwrap();
        std::os::unix::fs::symlink(&foreign, &path).unwrap();
        assert!(pin_socket(&path).is_err());
        let _connection = tokio::net::UnixStream::connect(socket_path(&pinned))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), listener.accept())
                .await
                .is_ok()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
