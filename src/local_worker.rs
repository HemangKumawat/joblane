//! The same installed binary owns the local PTY and key store; no external daemon.
use crate::{
    state::{ApiResult, App, id, internal},
    test_worker::TestWorker,
};
use std::{process::Stdio, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::Mutex,
    time::Duration,
};

pub async fn spawn(app: &App, user: &str) -> ApiResult<Arc<TestWorker>> {
    let runtime = std::env::temp_dir().join(format!("jl-{}", id()));
    crate::vault::private_dir(&runtime).map_err(internal)?;
    let data = crate::test_worker::data_path(app, user);
    crate::vault::private_dir(&data).map_err(internal)?;
    let home = data.join("home");
    crate::vault::private_dir(&home).map_err(internal)?;
    crate::terminal_context::rules(&home).map_err(internal)?;
    #[cfg(windows)]
    for folder in ["AppData/Local", "AppData/Roaming"] {
        crate::vault::private_dir(&home.join(folder)).map_err(internal)?;
    }
    let key = app.secrets_dir.join(format!("worker-{user}.key"));
    crate::vault::key(&key).map_err(internal)?;
    let token = format!("{}{}", id(), id());
    let mut command = Command::new(std::env::current_exe().map_err(internal)?);
    command.arg("--worker").current_dir(&home).env_clear();
    for name in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "JOBLANE_SHELL",
        "JOBLANE_SANDBOX",
    ]
    .into_iter()
    .chain(crate::runtime::WINDOWS_ENV)
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut paths = vec![home.join(".local/bin"), home.join(".npm/bin")];
    #[cfg(windows)]
    paths.push(home.join(".npm"));
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    command.env("PATH", std::env::join_paths(paths).map_err(internal)?);
    #[cfg(windows)]
    command
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("APPDATA", home.join("AppData/Roaming"));
    command
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("USER", "joblane")
        .env("LANG", "C.UTF-8")
        .env("JOBLANE_LOCAL_WORKER", "1")
        .env("JOBLANE_WORKER_DATA", &data)
        .env("JOBLANE_IPC", &runtime)
        .env("JOBLANE_WORKER_KEY_FILE", key)
        .env("JOBLANE_WORKER_TOKEN", &token)
        .env("TOKIO_WORKER_THREADS", "2")
        .env(
            "JOBLANE_MOCK_AI",
            std::env::var("JOBLANE_MOCK_AI").unwrap_or_default(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(internal)?;
    let ready = async {
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .map_err(|_| internal("Local worker startup timed out"))?
            .map_err(internal)?
            .ok_or_else(|| internal("Local worker exited before readiness"))?;
        let port: u16 = line.parse().map_err(internal)?;
        if port < 9999 {
            return Err(internal("Invalid worker port"));
        }
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-joblane-worker", token.parse().map_err(internal)?);
        let client = reqwest::Client::builder()
            .no_proxy()
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(internal)?;
        Ok((client, format!("http://127.0.0.1:{port}")))
    }
    .await;
    match ready {
        Ok((client, endpoint)) => Ok(Arc::new(TestWorker {
            runtime,
            client,
            endpoint,
            token,
            child: Mutex::new(child),
            #[cfg(target_os = "linux")]
            control_socket: None,
        })),
        Err(error) => {
            drop(child.stdin.take());
            if tokio::time::timeout(Duration::from_secs(3), child.wait())
                .await
                .is_err()
            {
                child.kill().await.map_err(internal)?;
            }
            std::fs::remove_dir_all(runtime).map_err(internal)?;
            Err(error)
        }
    }
}
