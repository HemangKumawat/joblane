use crate::worker::Worker;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub type ApiError = (StatusCode, &'static str);
pub type ApiResult<T> = Result<T, ApiError>;
pub fn internal(e: impl std::fmt::Display) -> ApiError {
    eprintln!("Joblane internal error: {e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "The operation failed. Retry or cancel this run.",
    )
}

pub struct Session {
    pub user: String,
    pub expires: u64,
}
pub struct Job {
    pub owner: String,
    pub page: String,
    pub worker: Arc<Worker>,
}
pub struct App {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub origin: String,
    pub donate_url: Option<String>,
    pub update_source: Option<crate::updates::Source>,
    pub update_slot: Semaphore,
    pub phone_config: Option<crate::phones::Config>,
    pub phones: Mutex<crate::phones::Phones>,
    pub fixture_origin: String,
    pub db: SqlitePool,
    pub secrets_dir: PathBuf,
    pub vault: Arc<crate::vault::Vault>,
    pub test_accounts: bool,
    pub local_mode: bool,
    pub launch_token: String,
    pub instance: String,
    pub stopping: tokio::sync::Notify,
    local_cookie: String,
    pub dummy_password: String,
    password_slots: Mutex<HashMap<String, Arc<Semaphore>>>,
    _instance_lock: std::fs::File,
    pub sessions: Mutex<HashMap<String, Session>>,
    pub jobs: Mutex<HashMap<String, Arc<Job>>>,
    pub terminals: Mutex<HashMap<String, Arc<crate::test_worker::TestWorker>>>,
    pub account_files: Mutex<()>,
    pub discovery_slot: Semaphore,
    owner_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    prepare_slots: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl App {
    pub async fn new(root: PathBuf, port: u16) -> Result<Self, Box<dyn std::error::Error>> {
        // The env var (even empty) overrides the compiled-in maintainer link for forks and tests.
        let donate_url = crate::support::url(
            &std::env::var("DONATE_URL").unwrap_or_else(|_| crate::support::DONATE_URL.into()),
        )?;
        let local_mode = match std::env::var("JOBLANE_MODE").as_deref().unwrap_or("local") {
            "local" => true,
            "multi" => false,
            _ => return Err("JOBLANE_MODE must be local or multi".into()),
        };
        let var = crate::runtime::state_dir();
        if !var.is_absolute() {
            return Err("JOBLANE_STATE_DIR must be absolute".into());
        }
        crate::vault::private_dir(&var)?;
        let instance_lock = crate::vault::private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(var.join("instance.lock"))?;
        instance_lock
            .try_lock()
            .map_err(|_| "State is in use; stop its owned process before maintenance")?;
        let launch_token = if local_mode {
            crate::applications::hash(&crate::vault::key(&var.join("launch-token"))?)
        } else {
            String::new()
        };
        let instance = crate::applications::hash(var.as_os_str().as_encoded_bytes());
        let secrets_dir = std::env::var_os("JOBLANE_SECRETS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                crate::runtime::home()
                    .join(".config/joblane")
                    .join(&instance[..16])
            });
        if !secrets_dir.is_absolute()
            || secrets_dir.starts_with(&root)
            || secrets_dir.starts_with(&var)
        {
            return Err("Secrets must be outside the repository and state directory".into());
        }
        crate::vault::private_dir(&secrets_dir)?;
        let marker = secrets_dir.join("joblane-keys");
        if !marker.exists() {
            // Disposable deletion guard: a torn marker refuses deletion; no user data depends on it.
            crate::vault::private_options()
                .write(true)
                .create_new(true)
                .open(&marker)?
                .write_all(b"joblane-key-store-v1")?;
        }
        let vault_dir = secrets_dir.join("accounts");
        crate::vault::private_dir(&vault_dir)?;
        let vault = Arc::new(crate::vault::Vault { dir: vault_dir });
        // ponytail: one local SQLite connection; enlarge only after measured contention.
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(var.join("joblane.sqlite"))
                    .pragma("secure_delete", "ON")
                    .create_if_missing(true),
            )
            .await?;
        let mut schema = db.begin().await?;
        sqlx::raw_sql("CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, owner TEXT NOT NULL, state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS applications (id TEXT PRIMARY KEY, owner TEXT NOT NULL, state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS saved_jobs (id TEXT PRIMARY KEY, owner TEXT NOT NULL, state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS profiles (owner TEXT PRIMARY KEY, state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS accounts (name TEXT PRIMARY KEY, password TEXT NOT NULL, created INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS phones (digest TEXT PRIMARY KEY, record TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS login_limits (bucket TEXT PRIMARY KEY, since INTEGER NOT NULL, attempts INTEGER NOT NULL);
            INSERT OR IGNORE INTO settings VALUES('discovery-enabled','0');")
            .execute(&mut *schema).await?;
        let app = Self {
            root,
            donate_url,
            update_source: crate::updates::source(
                option_env!("JOBLANE_RELEASE_REPO").unwrap_or(""),
                std::env::var("JOBLANE_UPDATE_URL").ok().as_deref(),
            )?,
            update_slot: Semaphore::new(1),
            data_dir: var,
            phone_config: crate::phones::Config::load(port)?,
            phones: Mutex::new(crate::phones::Phones::default()),
            origin: std::env::var("JOBLANE_ORIGIN")
                .unwrap_or_else(|_| format!("http://127.0.0.1:{port}")),
            fixture_origin: format!("http://127.0.0.1:{}", port + 1),
            db,
            secrets_dir,
            vault,
            test_accounts: std::env::var("JOBLANE_TEST_ACCOUNTS").as_deref() == Ok("1"),
            local_mode,
            launch_token,
            instance: id(),
            stopping: tokio::sync::Notify::new(),
            local_cookie: format!("{}{}", id(), id()),
            dummy_password: if local_mode {
                String::new()
            } else {
                crate::accounts::password_hash("nonexistent-account-random-placeholder")?
            },
            password_slots: Mutex::new(HashMap::new()),
            _instance_lock: instance_lock,
            sessions: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            terminals: Mutex::new(HashMap::new()),
            account_files: Mutex::new(()),
            discovery_slot: Semaphore::new(1),
            owner_locks: Mutex::new(HashMap::new()),
            prepare_slots: Mutex::new(HashMap::new()),
        };
        // Schema and initial account/mode become durable in one atomic transaction.
        crate::accounts::initialize(&app, &mut schema).await?;
        schema.commit().await?;
        crate::privacy::replay(&app).await.map_err(|e| e.1)?;
        let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id,owner,state FROM runs")
            .fetch_all(&app.db)
            .await?;
        for (id, owner, raw) in rows {
            let mut value = app
                .vault
                .decode(&owner, "run", &id, &raw)
                .map_err(|e| e.1)?;
            let status = value["status"].as_str().unwrap_or("").to_owned();
            if [
                "completed",
                "cancelled",
                "failed",
                "interrupted",
                "expired",
                "submitted-unconfirmed",
            ]
            .contains(&status.as_str())
            {
                continue;
            }
            value["reason"] = json!(if status == "submitting" {
                "Gateway restarted during submission. The form may have accepted it; do not retry automatically."
            } else {
                "Gateway restarted. Download the pack and start a fresh run."
            });
            value["status"] = json!(if status == "submitting" {
                "submitted-unconfirmed"
            } else {
                "interrupted"
            });
            sqlx::query("UPDATE runs SET state=? WHERE id=? AND owner=?")
                .bind(
                    app.vault
                        .encode(&owner, "run", &id, &value)
                        .map_err(|e| e.1)?,
                )
                .bind(id)
                .bind(owner)
                .execute(&app.db)
                .await?;
        }
        crate::phones::restore(&app).await.map_err(|e| e.1)?;
        Ok(app)
    }

    pub fn local_authorized(&self, headers: &HeaderMap) -> bool {
        let proof = headers
            .get("x-joblane-launch")
            .and_then(|v| v.to_str().ok())
            .or_else(|| {
                headers
                    .get("sec-websocket-protocol")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(',').find_map(|p| p.trim().strip_prefix("joblane.")))
            });
        self.local_cookie_authorized(headers)
            && proof.is_some_and(|v| {
                crate::applications::hash(v.as_bytes())
                    == crate::applications::hash(self.launch_token.as_bytes())
            })
    }
    pub fn local_cookie_authorized(&self, headers: &HeaderMap) -> bool {
        headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|c| {
                c.split(';').any(|part| {
                    part.trim().strip_prefix("joblane_local=").is_some_and(|v| {
                        crate::applications::hash(v.as_bytes())
                            == crate::applications::hash(self.local_cookie.as_bytes())
                    })
                })
            })
    }
    pub fn local_launch(&self, query: &str) -> bool {
        crate::applications::hash(query.as_bytes())
            == crate::applications::hash(format!("token={}", self.launch_token).as_bytes())
    }
    pub fn local_set_cookie(&self) -> String {
        format!(
            "joblane_local={}; HttpOnly; SameSite=Strict; Path=/{}",
            self.local_cookie,
            self.secure_cookie()
        )
    }
    pub fn secure_cookie(&self) -> &'static str {
        if self.origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        }
    }
    pub fn accepts_origin(&self, origin: &str) -> bool {
        if origin == self.origin {
            return true;
        }
        if !self.local_mode {
            return false;
        }
        let Ok(url) = reqwest::Url::parse(&self.origin) else {
            return false;
        };
        let port = url.port_or_known_default().unwrap_or(0);
        [
            format!("http://localhost:{port}"),
            format!("http://127.0.0.1:{port}"),
        ]
        .contains(&origin.to_owned())
    }
    pub async fn account_exists(&self, user: &str) -> ApiResult<()> {
        if crate::privacy::deletions(self)?.iter().any(|u| u == user) {
            return Err((StatusCode::UNAUTHORIZED, "Account deleted."));
        }
        let exists: i64 = sqlx::query_scalar("SELECT count(*) FROM accounts WHERE name=?")
            .bind(user)
            .fetch_one(&self.db)
            .await
            .map_err(internal)?;
        if exists == 1 {
            Ok(())
        } else {
            Err((StatusCode::UNAUTHORIZED, "Account unavailable."))
        }
    }
    pub async fn owner_lock(&self, user: &str) -> Arc<Mutex<()>> {
        self.owner_locks
            .lock()
            .await
            .entry(user.into())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
    pub async fn password_check(&self, user: &str) -> ApiResult<OwnedSemaphorePermit> {
        let invited = crate::runtime::invited(self.test_accounts);
        // Two invited accounts plus one shared unknown-user bucket: bounded hashing with
        // a reserved slot for each person, so one account cannot starve another's login.
        let bucket = if invited.iter().any(|name| name == user) {
            user
        } else {
            "unknown"
        };
        let slot = self
            .password_slots
            .lock()
            .await
            .entry(bucket.into())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone();
        slot.try_acquire_owned().map_err(|_| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "Your password check is busy. Retry shortly.",
            )
        })
    }
    pub async fn transition(&self, headers: &HeaderMap) -> ApiResult<OwnedMutexGuard<()>> {
        let user = self.auth(headers).await?;
        let guard = self.owner_lock(&user).await.lock_owned().await;
        self.auth(headers).await?;
        Ok(guard)
    }
    pub async fn preparation(&self, headers: &HeaderMap) -> ApiResult<OwnedSemaphorePermit> {
        let user = self.auth(headers).await?;
        let slot = self
            .prepare_slots
            .lock()
            .await
            .entry(user)
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone();
        slot.try_acquire_owned().map_err(|_| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "Your PDF check is already running. Wait and retry; other accounts are unaffected.",
            )
        })
    }
    pub async fn revoke(&self, user: &str) -> ApiResult<()> {
        if self.local_mode {
            crate::phones::forget(self).await?;
        }
        self.sessions.lock().await.retain(|_, s| s.user != user);
        let worker = self.terminals.lock().await.remove(user);
        if let Some(worker) = worker {
            worker.stop().await;
        }
        let jobs: Vec<_> = self
            .jobs
            .lock()
            .await
            .values()
            .filter(|j| j.owner == user)
            .cloned()
            .collect();
        for job in jobs {
            let active = ["starting", "running", "paused", "review"].contains(
                &job.worker.state.lock().await["status"]
                    .as_str()
                    .unwrap_or(""),
            );
            // stop() kills the worker regardless. One failed cancel must not leave later runs
            // alive or an account deletion half-done behind an already-synced journal entry.
            if active && let Err(e) = job.worker.call(json!({"op":"cancel"})).await {
                eprintln!("Revoke cancel failed: {}", e.1);
            }
            job.worker.stop().await;
        }
        Ok(())
    }
    pub async fn auth(&self, headers: &HeaderMap) -> ApiResult<String> {
        if self.local_mode {
            if crate::phones::is_phone(headers) {
                crate::phones::authorize(self, headers).await?;
            } else if !self.local_authorized(headers) {
                return Err((
                    StatusCode::UNAUTHORIZED,
                    "Open the launch URL printed by Joblane.",
                ));
            }
            self.account_exists("local").await?;
            return Ok("local".into());
        }
        let token = headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|c| {
                c.split(';')
                    .find_map(|p| p.trim().strip_prefix("joblane_session="))
            })
            .unwrap_or("");
        let sessions = self.sessions.lock().await;
        let session = sessions
            .get(token)
            .filter(|s| s.expires > now())
            .ok_or((StatusCode::UNAUTHORIZED, "Session expired. Sign in again."))?;
        let user = session.user.clone();
        drop(sessions);
        self.account_exists(&user).await?;
        Ok(user)
    }

    pub async fn owned(
        &self,
        headers: &HeaderMap,
        job: &str,
        page: Option<&str>,
    ) -> ApiResult<Arc<Job>> {
        let owner = self.auth(headers).await?;
        let jobs = self.jobs.lock().await;
        jobs.get(job)
            .filter(|j| j.owner == owner && page.is_none_or(|p| j.page == p))
            .cloned()
            .ok_or((StatusCode::NOT_FOUND, "Run or page unavailable."))
    }

    pub async fn saved(&self, headers: &HeaderMap, job: &str) -> ApiResult<Value> {
        let owner = self.auth(headers).await?;
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM runs WHERE id=? AND owner=?")
                .bind(job)
                .bind(&owner)
                .fetch_optional(&self.db)
                .await
                .map_err(internal)?;
        self.vault.decode(
            &owner,
            "run",
            job,
            &state.ok_or((StatusCode::NOT_FOUND, "Run unavailable."))?,
        )
    }

    pub async fn shutdown(&self) {
        self.phones.lock().await.stop();
        for (_, worker) in self.terminals.lock().await.drain() {
            worker.stop().await;
        }
        let jobs: Vec<_> = self.jobs.lock().await.values().cloned().collect();
        for job in jobs {
            if !["starting", "running", "paused", "review"].contains(
                &job.worker.state.lock().await["status"]
                    .as_str()
                    .unwrap_or(""),
            ) {
                continue;
            }
            if let Err(e) = job.worker.call(json!({"op":"cancel"})).await {
                eprintln!("Worker shutdown: {}", e.1);
            }
        }
    }
}
