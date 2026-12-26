// Public read API: https://freehire.me/docs/api (GET /agent/jobs/search).
use crate::state::{ApiResult, App, internal};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

const BODY_LIMIT: usize = 2 * 1024 * 1024;
const MALFORMED: &str = "Malformed reply from freehire.me. Try again later.";

fn local(app: &App) -> ApiResult<()> {
    if app.local_mode {
        Ok(())
    } else {
        Err((StatusCode::NOT_FOUND, "Not found."))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SaveJob {
    title: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    location: String,
    #[serde(default)]
    public_slug: String,
    posted_at: Option<String>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    job_key: String,
}
impl SaveJob {
    fn validate(&mut self) -> ApiResult<()> {
        let bad = || {
            (
                StatusCode::BAD_REQUEST,
                "Enter a job title, a valid job key or HTTP(S) link, and bounded job details.",
            )
        };
        if self.title.trim().is_empty()
            || [&self.title, &self.company, &self.location]
                .iter()
                .any(|v| v.len() > 500 || v.chars().any(char::is_control))
            || self.public_slug.len() > 200
            || self
                .posted_at
                .as_ref()
                .is_some_and(|v| v.len() > 128 || v.chars().any(char::is_control))
            || self.job_key.len() > 512
            || (!self.job_key.is_empty() && !crate::job_key::is_canonical(&self.job_key))
            || (self.job_key.is_empty() && self.url.is_empty())
        {
            return Err(bad());
        }
        if !self.url.is_empty() {
            let mut url = reqwest::Url::parse(&self.url).map_err(|_| bad())?;
            if self.url.chars().any(char::is_control)
                || !["http", "https"].contains(&url.scheme())
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(bad());
            }
            url.set_fragment(None);
            self.url = url.to_string();
            // Percent-encoding can grow a link; Start application accepts at most 2048 bytes.
            if self.url.len() > 2048 {
                return Err(bad());
            }
        }
        let mut end = self.description.len().min(16000);
        while !self.description.is_char_boundary(end) {
            end -= 1;
        }
        self.description.truncate(end);
        Ok(())
    }
}
async fn saved_rows(app: &App, owner: &str) -> ApiResult<Vec<Value>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,state FROM saved_jobs WHERE owner=? ORDER BY rowid DESC")
            .bind(owner)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    rows.into_iter()
        .map(|(id, raw)| app.vault.decode(owner, "saved_job", &id, &raw))
        .collect()
}
async fn saved_load(app: &App, headers: &HeaderMap, key: &str) -> ApiResult<Value> {
    let owner = app.auth(headers).await?;
    local(app)?;
    let raw: Option<String> =
        sqlx::query_scalar("SELECT state FROM saved_jobs WHERE id=? AND owner=?")
            .bind(key)
            .bind(&owner)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?;
    app.vault.decode(
        &owner,
        "saved_job",
        key,
        &raw.ok_or((StatusCode::NOT_FOUND, "Saved job unavailable."))?,
    )
}
pub async fn saved_list(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let owner = app.auth(&headers).await?;
    local(&app)?;
    Ok(Json(json!(saved_rows(&app, &owner).await?)))
}
pub async fn save_job(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(mut input): Json<SaveJob>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    local(&app)?;
    input.validate()?;
    let owner = app.auth(&headers).await?;
    let rows = saved_rows(&app, &owner).await?;
    for row in &rows {
        let same = if !input.job_key.is_empty()
            && row["job_key"].as_str().is_some_and(|v| !v.is_empty())
        {
            row["job_key"] == input.job_key
        } else {
            !input.url.is_empty() && row["url"] == input.url
        };
        if same {
            return Ok(Json(row.clone()));
        }
    }
    if rows.len() >= 200 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Saved jobs limit: 200. Delete a saved job before saving another.",
        ));
    }
    let id = crate::state::id();
    let mut value = serde_json::to_value(input).map_err(internal)?;
    value["id"] = json!(id);
    value["saved_at"] = json!(crate::state::now());
    value["status"] = json!("new");
    sqlx::query("INSERT INTO saved_jobs(id,owner,state) VALUES(?,?,?)")
        .bind(&id)
        .bind(&owner)
        .bind(app.vault.encode(&owner, "saved_job", &id, &value)?)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(value))
}
pub async fn saved_get(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(saved_load(&app, &headers, &key).await?))
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum SavedStatus {
    New,
    Applied,
    Expired,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobStatus {
    status: SavedStatus,
}
pub async fn saved_status(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<JobStatus>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    let mut value = saved_load(&app, &headers, &key).await?;
    let owner = app.auth(&headers).await?;
    value["status"] = json!(input.status);
    sqlx::query("UPDATE saved_jobs SET state=? WHERE id=? AND owner=?")
        .bind(app.vault.encode(&owner, "saved_job", &key, &value)?)
        .bind(key)
        .bind(owner)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(value))
}
pub async fn saved_delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let _guard = app.transition(&headers).await?;
    saved_load(&app, &headers, &key).await?;
    sqlx::query("DELETE FROM saved_jobs WHERE id=? AND owner=?")
        .bind(key)
        .bind(app.auth(&headers).await?)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn enabled(app: &App) -> ApiResult<bool> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name='discovery-enabled'")
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?;
    Ok(value.as_deref() == Some("1"))
}
pub async fn page(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<impl IntoResponse> {
    local(&app)?;
    Ok(crate::support::page(State(app), headers).await)
}
pub async fn settings(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    app.auth(&headers).await?;
    local(&app)?;
    Ok(Json(json!({"enabled":enabled(&app).await?})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    enabled: bool,
}
pub async fn save_settings(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<Setting>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    local(&app)?;
    sqlx::query("INSERT OR REPLACE INTO settings VALUES('discovery-enabled',?)")
        .bind(if input.enabled { "1" } else { "0" })
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(json!({"enabled":input.enabled})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Words {
    #[serde(default)]
    q: String,
}
#[derive(Deserialize, Serialize)]
struct Posting {
    public_slug: String,
    title: String,
    company: String,
    #[serde(default)]
    location: String,
    posted_at: Option<String>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    description: String,
    #[serde(skip_deserializing)]
    job_key: String,
}
#[derive(Deserialize, Serialize)]
struct Meta {
    total: u64,
    limit: u64,
    offset: u64,
}
#[derive(Deserialize, Serialize)]
struct Reply {
    data: Vec<Posting>,
    meta: Meta,
}
fn clip(text: &str, max: usize) -> String {
    let mut text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}
fn parse(bytes: &[u8]) -> ApiResult<Reply> {
    let bad = || (StatusCode::BAD_GATEWAY, MALFORMED);
    let mut reply: Reply = serde_json::from_slice(bytes).map_err(|_| bad())?;
    if reply.data.len() > 25
        || reply.meta.total < reply.data.len() as u64
        || reply.meta.offset != 0
        || !(1..=100).contains(&reply.meta.limit)
    {
        return Err(bad());
    }
    for job in &mut reply.data {
        // Shown results must pass SaveJob::validate, so clean them to its bounds here.
        for (field, max) in [
            (&mut job.title, 500),
            (&mut job.company, 500),
            (&mut job.location, 500),
            (&mut job.public_slug, 200),
        ] {
            *field = clip(field, max);
        }
        job.posted_at = job.posted_at.as_deref().map(|v| clip(v, 128));
        if job.public_slug.trim().is_empty() || job.title.trim().is_empty() {
            return Err(bad());
        }
        // Never turn untrusted posting links into script URLs or credential-bearing links,
        // and never show one that Save job (normalized, at most 2048 bytes) would refuse.
        if !job.url.is_empty() {
            let mut url = reqwest::Url::parse(&job.url).map_err(|_| bad())?;
            url.set_fragment(None);
            if !["https", "http"].contains(&url.scheme())
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || job.url.chars().any(char::is_control)
                || url.as_str().len() > 2048
            {
                return Err(bad());
            }
        }
        job.job_key = crate::job_key::make_key(&job.company, &job.title, &job.url);
        // A lossy title borrows the link's digit run, so a key can exceed Save job's 512 bytes.
        if !crate::job_key::is_canonical(&job.job_key) || job.job_key.len() > 512 {
            return Err(bad());
        }
    }
    Ok(reply)
}
pub async fn search(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(input): Query<Words>,
) -> ApiResult<Response> {
    app.auth(&headers).await?;
    local(&app)?;
    if !enabled(&app).await? {
        return Err((
            StatusCode::CONFLICT,
            "Job search is off. Turn it on in Settings.",
        ));
    }
    let words = input.q.trim();
    if words.is_empty() || input.q.len() > 200 || input.q.chars().any(char::is_control) {
        return Err((
            StatusCode::BAD_REQUEST,
            "Enter search words up to 200 bytes, without control characters.",
        ));
    }
    let _slot = app.discovery_slot.try_acquire().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "A job search is already running. Wait and retry.",
        )
    })?;
    let unreachable = || {
        (
            StatusCode::BAD_GATEWAY,
            "Could not reach freehire.me. Check your connection and try again.",
        )
    };
    let override_url = std::env::var("JOBLANE_FREEHIRE_URL").ok();
    let endpoint = override_url
        .as_deref()
        .unwrap_or("https://freehire.me/api/v1/agent/jobs/search");
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(std::time::Duration::from_secs(25))
        .user_agent(concat!(
            "Joblane/",
            env!("CARGO_PKG_VERSION"),
            " (freehire search)"
        ));
    if override_url.is_some() {
        builder = builder.no_proxy();
    } else {
        builder = builder.https_only(true);
    }
    let mut response = builder
        .build()
        .map_err(|_| unreachable())?
        .get(endpoint)
        .query(&[
            ("q", words),
            ("description_format", "text"),
            ("limit", "25"),
            ("offset", "0"),
        ])
        .send()
        .await
        .map_err(|_| unreachable())?;
    if response.status() != StatusCode::OK {
        return Ok((
            StatusCode::BAD_GATEWAY,
            format!(
                "freehire.me returned HTTP {}. Try again later.",
                response.status().as_u16()
            ),
        )
            .into_response());
    }
    let too_large = || {
        (
            StatusCode::BAD_GATEWAY,
            "freehire.me reply is too large (limit 2 MiB). Narrow your search words.",
        )
    };
    if response
        .content_length()
        .is_some_and(|n| n > BODY_LIMIT as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unreachable())? {
        if bytes.len() + chunk.len() > BODY_LIMIT {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Json(parse(&bytes)?).into_response())
}

#[cfg(test)]
#[path = "../tests/discover_bounds.rs"]
mod tests;
