//! Use the owner's browser, or a pinned first-use headless shell; never ship a browser.
use std::path::PathBuf;
const VERSION: &str = "155.0.8059.84";
const SHA256: &str = "a5d71b91aa996fef00517cd212b2dfb816b43055edefbe727e6fd562d4ae1f9c";
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub async fn executable() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("CHROMIUM_PATH") {
        let path = PathBuf::from(path);
        if !path.is_absolute() || !path.is_file() {
            return Err("CHROMIUM_PATH must name an installed browser".into());
        }
        return Ok(path);
    }
    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
    ] {
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let path = dir.join(name);
            if path.is_absolute() && path.is_file() {
                return Ok(path);
            }
        }
    }
    #[allow(unused_mut)]
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    candidates.extend(
        [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ]
        .map(PathBuf::from),
    );
    #[cfg(windows)]
    for name in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(name) {
            for browser in [
                "Google/Chrome/Application/chrome.exe",
                "Microsoft/Edge/Application/msedge.exe",
            ] {
                candidates.push(PathBuf::from(&base).join(browser));
            }
        }
    }
    if let Some(path) = candidates
        .into_iter()
        .find(|p: &PathBuf| p.is_absolute() && p.is_file())
    {
        return Ok(path);
    }
    download().await
}
async fn download() -> Result<PathBuf> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err(
            "Install Chrome, Edge or Chromium and set CHROMIUM_PATH on this platform".into(),
        );
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::runtime::home().join(".local/share"));
    let base = data.join("joblane/browsers");
    tokio::fs::create_dir_all(&base).await?;
    let dest = base.join(VERSION);
    let executable = dest.join("chrome-headless-shell-linux64/chrome-headless-shell");
    if executable.is_file() {
        return Ok(executable);
    }
    let temp = base.join(crate::state::id());
    tokio::fs::create_dir(&temp).await?;
    let result = async {
        // Idle timeouts, not a total deadline: a slow but live connection still finishes 125 MB.
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()?;
        let url = format!(
            "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/linux64/chrome-headless-shell-linux64.zip"
        );
        let mut response = client.get(url).send().await?.error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 180_000_000 {
                return Err("Browser download too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        if crate::applications::hash(&bytes) != SHA256 {
            return Err("Browser checksum mismatch".into());
        }
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        let mut expanded = 0;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let name = entry.enclosed_name().ok_or("Invalid browser archive path")?;
            if entry.is_symlink() || !name.starts_with("chrome-headless-shell-linux64") {
                return Err("Invalid browser archive entry".into());
            }
            expanded += entry.size();
            if expanded > 400_000_000 {
                return Err("Browser archive too large".into());
            }
            let path = temp.join(name);
            if entry.is_dir() {
                std::fs::create_dir_all(path)?;
            } else {
                std::fs::create_dir_all(path.parent().unwrap())?;
                std::io::copy(&mut entry, &mut std::fs::File::create(&path)?)?;
                #[cfg(unix)]
                {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.unix_mode().unwrap_or(0o600) & 0o700;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
                }
            }
        }
        // Concurrent first use may have installed the same verified version already.
        if !executable.is_file() {
            std::fs::rename(&temp, &dest)?;
        }
        Ok(executable)
    }
    .await;
    if temp.exists() {
        tokio::fs::remove_dir_all(temp).await?;
    }
    result
}
