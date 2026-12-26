use crate::state::{ApiResult, App};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub struct Source {
    repository: String,
    endpoint: String,
    fixture: bool,
}

pub fn source(repository: &str, fixture: Option<&str>) -> Result<Option<Source>, &'static str> {
    let valid = |repo: &str| {
        regex::Regex::new(r"\A[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z")
            .unwrap()
            .is_match(repo)
            && !repo.contains("..")
    };
    if !repository.is_empty() && !valid(repository) {
        return Err("JOBLANE_RELEASE_REPO must be owner/repository without '..'");
    }
    if let Some(value) = fixture.filter(|v| !v.is_empty()) {
        let error = "JOBLANE_UPDATE_URL must be a numeric loopback HTTP URL at /repos/owner/repository/releases/latest";
        let url = reqwest::Url::parse(value).map_err(|_| error)?;
        let repo = url
            .path()
            .strip_prefix("/repos/")
            .and_then(|v| v.strip_suffix("/releases/latest"))
            .ok_or(error)?;
        if url.scheme() != "http"
            || !url
                .host_str()
                .and_then(|v| v.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
                .is_some_and(|v| v.is_loopback())
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || value.chars().any(char::is_control)
            || !valid(repo)
        {
            return Err(error);
        }
        // A test fixture supplies its synthetic repository in the same path as GitHub's API.
        return Ok(Some(Source {
            repository: repo.into(),
            endpoint: url.to_string(),
            fixture: true,
        }));
    }
    Ok((!repository.is_empty()).then(|| Source {
        repository: repository.into(),
        endpoint: format!("https://api.github.com/repos/{repository}/releases/latest"),
        fixture: false,
    }))
}

fn version(tag: &str) -> Option<[u64; 3]> {
    let parts: Vec<_> = tag.strip_prefix('v').unwrap_or(tag).split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut version = [0; 3];
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty()
            || !part.bytes().all(|c| c.is_ascii_digit())
            || part.len() > 1 && part.starts_with('0')
        {
            return None;
        }
        version[i] = part.parse().ok()?;
    }
    Some(version)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {}

pub async fn check(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(_): Json<Check>,
) -> ApiResult<Json<Value>> {
    app.auth(&headers).await?;
    if !app.local_mode {
        return Err((StatusCode::NOT_FOUND, "Not found."));
    }
    if crate::phones::is_phone(&headers) {
        return Err((StatusCode::FORBIDDEN, "Check for updates on your laptop."));
    }
    let source = app.update_source.as_ref().ok_or((
        StatusCode::NOT_FOUND,
        "Update checks are not configured for this build.",
    ))?;
    let _slot = app.update_slot.try_acquire().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "An update check is already running. Wait and retry.",
        )
    })?;
    let unreachable = || {
        (
            StatusCode::BAD_GATEWAY,
            "Could not reach GitHub. Check your connection and try again.",
        )
    };
    let mut builder = reqwest::Client::builder()
        .https_only(!source.fixture)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(concat!(
            "Joblane/",
            env!("CARGO_PKG_VERSION"),
            " (update check)"
        ));
    if source.fixture {
        builder = builder.no_proxy();
    }
    let mut response = builder
        .build()
        .map_err(|_| unreachable())?
        .get(&source.endpoint)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| unreachable())?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(Json(
            json!({"message":"No release yet on GitHub.","command":null}),
        ));
    }
    if response.status() != StatusCode::OK {
        let message = if response.status().is_redirection() {
            format!(
                "GitHub returned HTTP {}; redirects are refused.",
                response.status().as_u16()
            )
        } else {
            format!(
                "GitHub returned HTTP {}. Try again later.",
                response.status().as_u16()
            )
        };
        // Response text is deliberately not relayed: it may contain untrusted details.
        return Ok(Json(json!({"message":message,"command":null})));
    }
    const LIMIT: usize = 256 * 1024;
    let oversized = || {
        (
            StatusCode::BAD_GATEWAY,
            "GitHub reply is too large (limit 256 KiB). Try again later.",
        )
    };
    if response.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err(oversized());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unreachable())? {
        if bytes.len() + chunk.len() > LIMIT {
            return Err(oversized());
        }
        bytes.extend_from_slice(&chunk);
    }
    let malformed = || {
        (
            StatusCode::BAD_GATEWAY,
            "GitHub did not return a valid stable release version. Try again later.",
        )
    };
    let reply: Value = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    let tag = reply["tag_name"].as_str().ok_or_else(malformed)?;
    let latest = version(tag).ok_or_else(malformed)?;
    let current = env!("CARGO_PKG_VERSION");
    let installed = version(current).ok_or_else(malformed)?;
    let latest_text = tag.strip_prefix('v').unwrap_or(tag);
    if latest <= installed {
        return Ok(Json(
            json!({"message":format!("Joblane {current} is up to date (latest release: {latest_text})."),"command":null}),
        ));
    }
    // The installers replace <JOBLANE_INSTALL_DIR>/joblane, so aim them at this running copy.
    // ponytail: a non-UTF-8 or control-character folder falls back to the installer default.
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent()?.to_str().map(String::from))
        .filter(|dir| !dir.chars().any(char::is_control));
    let command = install_command(&source.repository, dir.as_deref(), cfg!(windows));
    let shell = if cfg!(windows) { " in PowerShell" } else { "" };
    Ok(Json(
        json!({"message":format!("Joblane {latest_text} is available (installed: {current}). Stop Joblane first, then run this install command{shell} and start Joblane again."),"command":command}),
    ))
}

fn install_command(repository: &str, dir: Option<&str>, windows: bool) -> String {
    let base = format!("https://github.com/{repository}/releases/latest/download");
    match (dir, windows) {
        (None, true) => format!("irm {base}/install.ps1 | iex"),
        (None, false) => format!("curl -fsSL {base}/install.sh | sh"),
        (Some(dir), true) => {
            // PowerShell single-quoted strings end at any of these quote characters; doubling escapes them.
            let mut quoted = String::new();
            for c in dir.chars() {
                if "'\u{2018}\u{2019}\u{201A}\u{201B}".contains(c) {
                    quoted.push(c);
                }
                quoted.push(c);
            }
            format!("$env:JOBLANE_INSTALL_DIR='{quoted}'; irm {base}/install.ps1 | iex")
        }
        (Some(dir), false) => format!(
            "curl -fsSL {base}/install.sh | JOBLANE_INSTALL_DIR='{}' sh",
            dir.replace('\'', "'\\''")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repository_and_fixture_are_bounded_to_their_trust_boundary() {
        assert!(source("", None).unwrap().is_none());
        let release = source("example/project", None).unwrap().unwrap();
        assert_eq!(
            release.endpoint,
            "https://api.github.com/repos/example/project/releases/latest"
        );
        assert!(!release.fixture);
        for repo in [
            "../project",
            "owner/repo/extra",
            "owner/",
            "owner/repo\n",
            "owner/repo;command",
        ] {
            assert!(source(repo, None).is_err());
        }
        for url in [
            "http://127.0.0.1:12345/repos/synthetic/joblane/releases/latest",
            "http://[::1]:12345/repos/synthetic/joblane/releases/latest",
        ] {
            assert!(source("", Some(url)).unwrap().unwrap().fixture);
        }
        for url in [
            "https://127.0.0.1/repos/a/b/releases/latest",
            "http://example.org/repos/a/b/releases/latest",
            "http://localhost/repos/a/b/releases/latest",
            "http://127.0.0.1@evil.invalid/repos/a/b/releases/latest",
            "http://127.0.0.1/repos/a/b/releases/latest?next=x",
            "http://127.0.0.1/repos/a/b/releases/latest#x",
            "http://127.0.0.1/other",
        ] {
            assert!(source("", Some(url)).is_err(), "{url}");
        }
    }
    #[test]
    fn install_command_targets_the_running_folder_with_inert_quoting() {
        let base = "https://github.com/o/r/releases/latest/download";
        assert_eq!(
            install_command("o/r", None, false),
            format!("curl -fsSL {base}/install.sh | sh")
        );
        assert_eq!(
            install_command("o/r", Some("/opt/it's $(x)"), false),
            format!("curl -fsSL {base}/install.sh | JOBLANE_INSTALL_DIR='/opt/it'\\''s $(x)' sh")
        );
        assert_eq!(
            install_command("o/r", Some("C:\\Joe's \u{2019}$(x)"), true),
            format!(
                "$env:JOBLANE_INSTALL_DIR='C:\\Joe''s \u{2019}\u{2019}$(x)'; irm {base}/install.ps1 | iex"
            )
        );
    }
    #[test]
    fn stable_versions_compare_numerically_and_strip_v() {
        assert_eq!(version("v0.1.0"), version("0.1.0"));
        assert!(version("0.10.0").unwrap() > version("0.2.9").unwrap());
        assert!(version("1.0.0").unwrap() > version("0.99.99").unwrap());
        for tag in [
            "",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.3-rc.1",
            "<script>",
            "1.2.3\n",
            "1.2.99999999999999999999999999",
        ] {
            assert!(version(tag).is_none(), "{tag}");
        }
    }
}
