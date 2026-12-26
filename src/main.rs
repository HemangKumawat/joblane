mod accounts;
mod ai;
mod api;
mod application_drafts;
mod application_fixtures;
mod application_flow;
mod applications;
mod ats;
mod backup;
mod browser_install;
mod browser_page;
mod browser_worker;
mod cdp;
mod discover;
mod fit;
mod fixtures;
mod job_key;
mod keys;
mod lifecycle;
mod local_worker;
mod pdf;
mod pdf_compat;
mod pdf_limit;
mod pdf_streams;
mod phones;
mod privacy;
mod profile;
mod pty;
mod routes;
mod runtime;
mod security;
mod state;
mod support;
mod terminal;
mod terminal_context;
mod test_worker;
mod third_party;
mod tracking;
mod transport;
mod updates;
mod vault;
#[cfg(windows)]
mod vault_windows;
#[cfg(all(test, windows))]
#[path = "../tests/windows_vault.rs"]
mod windows_vault_tests;
mod worker;
mod worker_server;

use state::App;
use std::{path::PathBuf, sync::Arc};

// ponytail: two async workers for the local UI; raise only after measured contention.
#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Every engine can hold private documents or keys; never persist them in a Unix core dump.
    #[cfg(unix)]
    if unsafe {
        libc::setrlimit(
            libc::RLIMIT_CORE,
            &libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            },
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let engine = std::env::args().nth(1);
    if engine.as_deref() == Some("check") {
        let cv_path = std::env::args()
            .nth(2)
            .ok_or("usage: joblane check <cv.pdf> [job-description.txt]")?;
        let jd_text = match std::env::args().nth(3) {
            Some(p) => {
                std::fs::read_to_string(&p).map_err(|e| format!("read job description {p}: {e}"))?
            }
            None => String::new(),
        };
        let pdf_bytes = std::fs::read(&cv_path).map_err(|e| format!("read CV {cv_path}: {e}"))?;
        if pdf_bytes.len() > 2_000_000 {
            return Err("PDF exceeds 2 MB CLI limit".into());
        }
        use base64::Engine as _;
        let cfg = serde_json::json!({
            "cv_base64": base64::engine::general_purpose::STANDARD.encode(&pdf_bytes),
            "job_text": jd_text,
            "confirmed_facts": ""
        });
        let out = pdf::inspect_value(cfg)
            .await
            .map_err(|e| e as Box<dyn std::error::Error>)?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    if matches!(
        engine.as_deref(),
        Some("start" | "stop" | "status" | "uninstall")
    ) {
        return lifecycle::command(engine.as_deref().unwrap()).await;
    }
    if matches!(
        engine.as_deref(),
        Some("--browser-worker" | "--inspect-pdf")
    ) {
        let result = if engine.as_deref() == Some("--browser-worker") {
            browser_worker::run().await
        } else {
            pdf_limit::apply().map_err(|e| e as Box<dyn std::error::Error>)?;
            pdf::run().await
        };
        return result.map_err(|e| e as Box<dyn std::error::Error>);
    }
    // RRSI measurements refuse anything but the release profile users run.
    if std::env::args().nth(1).as_deref() == Some("--build-profile") {
        println!(
            "{}",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        return Ok(());
    }
    if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--test-worker" | "--worker")
    ) {
        return worker_server::run().await;
    }
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    let root = std::env::var_os("JOBLANE_ROOT")
        .map(PathBuf::from)
        // The executable file itself: an installed binary has no checkout folder to keep secrets out of.
        .unwrap_or_else(|| std::env::current_exe().expect("Executable path"));
    let port: u16 = std::env::var("JOBLANE_PORT")
        .unwrap_or("10090".into())
        .parse()?;
    if port < 9999 || port == u16::MAX {
        return Err("Use an allowed loopback port >=9999".into());
    }
    let app = Arc::new(App::new(root, port).await?);
    match std::env::args().nth(1).as_deref() {
        Some("--backup") => {
            let path = backup::save(&app).await?;
            println!("Encrypted backup: {}", path.display());
            return Ok(());
        }
        Some("--restore") => {
            let path = std::env::args()
                .nth(2)
                .ok_or("Supply an absolute backup path")?;
            if !std::path::Path::new(&path).is_absolute() {
                return Err("Backup path must be absolute".into());
            }
            backup::restore(&app, std::path::Path::new(&path)).await?;
            println!("Restore complete; separate deletion journal replayed; sessions revoked.");
            return Ok(());
        }
        Some("--prune-backups") => {
            println!("Expired backups removed: {}", backup::prune(&app)?);
            return Ok(());
        }
        Some(_) => return Err("Unknown command".into()),
        None => {}
    }
    phones::listen(app.clone()).await;
    let router = routes::router(app.clone());
    let fixture_listener = tokio::net::TcpListener::bind(("127.0.0.1", port + 1)).await?;
    lifecycle::record(&app)?;
    println!(
        "Joblane {}: {}",
        if app.local_mode {
            "local workspace"
        } else {
            "multi-account workspace"
        },
        if app.local_mode {
            format!("{}/?token={}", app.origin, app.launch_token)
        } else {
            app.origin.clone()
        }
    );
    if !app.local_mode {
        println!(
            "Account passwords: {}/invites.txt (mode 0600, outside repository)",
            app.secrets_dir.display()
        );
    }
    let fixture_server = axum::serve(fixture_listener, fixtures::router()).into_future();
    let cleanup_app = app.clone();
    let cleanup = tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let expired: std::collections::HashSet<_> = {
                let mut sessions = cleanup_app.sessions.lock().await;
                let expired = sessions
                    .values()
                    .filter(|s| s.expires <= state::now())
                    .map(|s| s.user.clone())
                    .collect::<std::collections::HashSet<_>>();
                sessions.retain(|_, s| s.expires > state::now());
                expired
                    .into_iter()
                    .filter(|u| !sessions.values().any(|s| &s.user == u))
                    .collect()
            };
            for user in expired {
                let lock = cleanup_app.owner_lock(&user).await;
                let _guard = lock.lock().await;
                if let Err(e) = cleanup_app.revoke(&user).await {
                    eprintln!("Session cleanup: {}", e.1);
                }
            }
            if let Err(e) = sqlx::query("DELETE FROM login_limits WHERE since<?")
                .bind(state::now() as i64 - 7 * 86400)
                .execute(&cleanup_app.db)
                .await
            {
                eprintln!("Security retention failed: {e}");
            }
        }
    });
    tokio::select! {
        result = transport::serve(router,&app.origin,port) => result?,
        result = fixture_server => result?,
        _ = tokio::signal::ctrl_c() => {},
        _ = runtime::terminate()? => {},
        _ = app.stopping.notified() => {},
    }
    cleanup.abort();
    app.shutdown().await;
    Ok(())
}
