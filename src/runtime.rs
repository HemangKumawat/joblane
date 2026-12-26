use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .expect("HOME must be set")
}
pub fn state_dir() -> PathBuf {
    std::env::var_os("JOBLANE_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let data = if cfg!(windows) {
                std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(home)
            } else if cfg!(target_os = "macos") {
                home().join("Library/Application Support")
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home().join(".local/share"))
            };
            data.join("joblane/state")
        })
}
/// Standard non-secret Windows variables that shells, npm and CLI installers expect.
pub const WINDOWS_ENV: [&str; 11] = [
    "PATHEXT",
    "ComSpec",
    "SystemDrive",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramData",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "USERNAME",
    "COMPUTERNAME",
];
/// Registers SIGTERM now, not on first poll, so a signal during setup still runs cleanup.
pub fn terminate() -> std::io::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    let mut signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    Ok(async move {
        #[cfg(unix)]
        signal.recv().await;
        #[cfg(not(unix))]
        std::future::pending::<()>().await;
    })
}
pub fn browser_env(command: &mut tokio::process::Command) {
    command.env("TOKIO_WORKER_THREADS", "2");
    for name in [
        "CHROMIUM_PATH",
        "HOME",
        "XDG_DATA_HOME",
        "PATH",
        "USERPROFILE",
        "SystemRoot",
        "WINDIR",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ]
    .into_iter()
    .chain(WINDOWS_ENV)
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}
pub fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && user.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
pub fn invited(test: bool) -> Vec<String> {
    if test {
        vec!["demo_a".into(), "demo_b".into()]
    } else {
        std::env::var("JOBLANE_INVITE_USERS")
            .unwrap_or("user_a,user_b".into())
            .split(',')
            .map(str::to_owned)
            .collect()
    }
}
