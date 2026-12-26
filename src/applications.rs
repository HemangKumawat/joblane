use crate::state::{ApiResult, App, id, internal, now};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    time::{Duration, timeout},
};

pub fn bad(message: &'static str) -> crate::state::ApiError {
    (StatusCode::BAD_REQUEST, message)
}
pub fn conflict(message: &'static str) -> crate::state::ApiError {
    (StatusCode::CONFLICT, message)
}
pub fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    pub name: String,
    pub email: String,
    pub phone: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerRow {
    pub question: String,
    pub answer: String,
    pub limit: Option<u32>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub filename: String,
    pub cv_base64: String,
    pub job_url: String,
    #[serde(default)]
    pub job_text: String,
    pub fields: Fields,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub answers: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answer_rows: Vec<AnswerRow>,
    #[serde(default)]
    pub confirmed_facts: String,
    pub synthetic_only: bool,
}
pub async fn load(app: &App, headers: &HeaderMap, key: &str) -> ApiResult<Value> {
    let owner = app.auth(headers).await?;
    let raw: Option<String> =
        sqlx::query_scalar("SELECT state FROM applications WHERE id=? AND owner=?")
            .bind(key)
            .bind(&owner)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?;
    app.vault.decode(
        &owner,
        "application",
        key,
        &raw.ok_or((StatusCode::NOT_FOUND, "Application unavailable."))?,
    )
}
pub async fn save(app: &App, value: &Value) -> ApiResult<()> {
    let owner = value["owner"]
        .as_str()
        .ok_or_else(|| internal("Missing application owner"))?;
    let id = value["id"]
        .as_str()
        .ok_or_else(|| internal("Missing application id"))?;
    sqlx::query("UPDATE applications SET state=? WHERE id=? AND owner=?")
        .bind(app.vault.encode(owner, "application", id, value)?)
        .bind(id)
        .bind(owner)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(())
}
pub fn kind(app: &App, input: &Input) -> ApiResult<Option<String>> {
    let url =
        reqwest::Url::parse(&input.job_url).map_err(|_| bad("Enter an HTTP or HTTPS job URL."))?;
    if !["http", "https"].contains(&url.scheme())
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(bad("Enter a job URL without credentials or fragments."));
    }
    Ok(["greenhouse", "personio", "ambiguous"]
        .into_iter()
        .find(|k| input.job_url == format!("{}/posting/{k}", app.fixture_origin))
        .map(str::to_owned))
}
async fn prepare(app: &App, input: Input, key: &str, owner: &str) -> ApiResult<Value> {
    if input.answers.len() > 4000 {
        return Err(bad("Application answers are limited to 4000 UTF-8 bytes."));
    }
    if !input.answer_rows.is_empty() {
        let compiled = input
            .answer_rows
            .iter()
            .map(|row| {
                if row.question.is_empty() {
                    row.answer.clone()
                } else {
                    format!("{}\n{}", row.question, row.answer)
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if input.answers != compiled {
            return Err(bad("Application answers must match the question rows."));
        }
    }
    if !input.synthetic_only {
        return Err(bad(if app.local_mode {
            "Tick the consent box to continue."
        } else {
            "Only synthetic test CVs are supported until personal worker VMs and privacy controls are released."
        }));
    }
    if input.filename.len() > 100
        || input.filename.is_empty()
        || input.filename.contains("..")
        || input.filename.starts_with('.')
        || !input
            .filename
            .chars()
            .all(|c| c.is_alphanumeric() || " _-.()+,".contains(c))
    {
        return Err(bad("Use a simple filename without paths or traversal."));
    }
    if !input.filename.to_lowercase().ends_with(".pdf") {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "DOCX is unsupported in this version. Export a text PDF.",
        ));
    }
    if input.cv_base64.len() > 2_666_668 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "PDF limit is 2 MB."));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&input.cv_base64)
        .map_err(|_| bad("Invalid PDF encoding."))?;
    if bytes.len() > 2_000_000 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "PDF limit is 2 MB."));
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err(bad("The upload has no PDF header."));
    }
    if input.job_url.len() > 2048
        || input.job_text.len() > 16000
        || input.cover.len() > 8000
        || input.answer_rows.len() > 30
        || input.answer_rows.iter().any(|row| {
            row.question.chars().count() > 300 || row.answer.chars().count() > 4000
        })
        // A new application snapshots up to 8000 profile-fact bytes plus declared languages/permit.
        || input.confirmed_facts.len() > 16000
        || input.fields.name.len() > 120
        || input.fields.email.len() > 254
        || input.fields.phone.len() > 80
        || input.fields.name.trim().is_empty()
        || !input.fields.email.contains('@')
        || [&input.fields.name, &input.fields.email, &input.fields.phone]
            .iter()
            .any(|s| s.chars().any(char::is_control))
    {
        return Err(bad("Check the contact fields and document lengths."));
    }
    let site = kind(app, &input)?;
    let host_check = if site.is_some() {
        "owned".to_owned()
    } else {
        let url = reqwest::Url::parse(&input.job_url)
            .map_err(|_| bad("Enter an HTTP or HTTPS job URL."))?;
        let host = url.host_str().unwrap_or_default();
        // Informational provenance only; employer automation still requires permission.
        [
            "greenhouse.io",
            "lever.co",
            "myworkdayjobs.com",
            "workday.com",
            "ashbyhq.com",
            "smartrecruiters.com",
            "workable.com",
            "personio.de",
            "personio.com",
            "join.com",
            "softgarden.io",
            "recruitee.com",
            "teamtailor.com",
            "stepstone.de",
        ]
        .into_iter()
        .find(|apex| host == *apex || host.ends_with(&format!(".{apex}")))
        .map(|apex| format!("known:{apex}"))
        .unwrap_or_else(|| "unverified".to_owned())
    };
    let linked = reqwest::Url::parse(&input.job_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| h == "linkedin.com" || h.ends_with(".linkedin.com"))
        || input.job_url.ends_with("/posting/linkedin");
    let payload = json!({"cv_base64":input.cv_base64,"job_text":input.job_text,"confirmed_facts":input.confirmed_facts,"fetch_url":site.as_ref().map(|_| &input.job_url)});
    // First-use browser installation must finish before the bounded PDF/posting timeout.
    let browser = if site.is_some() {
        Some(
            crate::browser_install::executable()
                .await
                .map_err(internal)?,
        )
    } else {
        None
    };
    // Untrusted compressed PDFs are inspected in a bounded native subprocess.
    // One inspector per owner; its entry point caps new memory at 1 GiB on every platform.
    // Bounded page/Form inflation protects the common path; the cap also covers upstream decoders.
    #[cfg(target_os = "linux")]
    let mut command = Command::new("/usr/bin/prlimit");
    #[cfg(target_os = "linux")]
    command
        .args(["--data=1073741824", "--"])
        .arg(std::env::current_exe().map_err(internal)?);
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(std::env::current_exe().map_err(internal)?);
    command.env_clear();
    crate::runtime::browser_env(&mut command);
    #[cfg(unix)]
    command.env("PATH", "/usr/bin:/bin");
    let mut child = command
        .arg("--inspect-pdf")
        .current_dir(&app.data_dir)
        .env("LANG", "C.UTF-8")
        .envs(browser.map(|path| ("CHROMIUM_PATH", path)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(internal)?;
    let mut stdin = child.stdin.take().unwrap();
    // One deadline covers the upload too: an inspector that never drains its stdin must not
    // hold this owner's single preparation slot until restart.
    let output = timeout(Duration::from_secs(22), async {
        stdin.write_all(payload.to_string().as_bytes()).await?;
        drop(stdin);
        child.wait_with_output().await
    })
    .await
    .map_err(|_| bad("PDF/posting inspection timed out. Try a simpler text PDF."))?
    .map_err(internal)?;
    if !output.status.success() {
        eprintln!(
            "PDF inspector failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Err(bad(
            "PDF/posting inspection failed. The PDF may be encrypted or malformed, or the owned posting unavailable.",
        ));
    }
    let mut parsed: Value = serde_json::from_slice(&output.stdout).map_err(internal)?;
    parsed["report"]["fit"] = crate::fit::check(
        parsed["posting"].as_str().unwrap_or_default(),
        &crate::profile::load(app, owner).await?,
    );
    let fingerprint = hash(serde_json::to_vec(&input).map_err(internal)?.as_slice());
    Ok(
        json!({"id":key,"owner":owner,"created_at":now(),"status":"prepared","input":input,"report":parsed["report"],"posting":parsed["posting"],
        "hash":fingerprint,"cv_hash":hash(&bytes),"cover_hash":hash(input.cover.as_bytes()),"answers_hash":hash(input.answers.as_bytes()),
        "approval":null,"run":null,"site":site,"host_check":host_check,"permission":{"allowed":site.is_some(),"method":if site.is_some(){"owned-local-browser-form"}else{"manual"},
            "evidence":if site.is_some(){"Operator-owned synthetic fixture; no real application. Permission is scoped to this exact posting and form method."}else if linked{"LinkedIn browser automation is excluded. Download the pack and use your own browser."}else{"No employer/method permission recorded. Download the pack and use your own browser."},"checked_at":now()}}),
    )
}
pub async fn public(app: &App, headers: &HeaderMap, mut value: Value) -> ApiResult<Value> {
    if let Some(run) = value["run"].as_str() {
        let run = app.saved(headers, run).await?;
        value["status"] = json!(match run["status"].as_str().unwrap_or("interrupted") {
            "completed" => "submitted",
            "review" =>
                if value["approval"].is_null() {
                    "review"
                } else {
                    "approved"
                },
            other => other,
        });
        value["browser"] = run.clone();
        if run["status"] == "completed" || run["status"] == "submitted-unconfirmed" {
            value["receipt"] = json!({"job_url":value["input"]["job_url"],"hash":value["hash"],"cv_hash":value["cv_hash"],"cover_hash":value["cover_hash"],"answers_hash":value["answers_hash"],
                "filename":value["input"]["filename"],"sent": {"fields":value["input"]["fields"],"cover":value["input"]["cover"],"answers":value["input"]["answers"]},"browser":run["receipt"],"outcome":value["status"],"attempted_at":value["attempted_at"],"screenshot":if run["status"]=="completed"{json!(format!("/api/jobs/{}/confirmation",run["id"].as_str().unwrap()))}else{Value::Null}});
        }
    }
    value["tracking"] = crate::tracking::record(&value);
    value.as_object_mut().unwrap().remove("owner");
    value["input"].as_object_mut().unwrap().remove("cv_base64");
    Ok(value)
}
pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> ApiResult<Json<Value>> {
    let owner = app.auth(&headers).await?;
    let _permit = app.preparation(&headers).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM applications WHERE owner=?")
        .bind(&owner)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    if count >= if app.local_mode { 50 } else { 20 } {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            if app.local_mode {
                "Local workspace limit: fifty applications. Delete an application first."
            } else {
                "Synthetic preview limit: twenty applications. Delete a test application first."
            },
        ));
    }
    let key = id();
    let value = prepare(&app, input, &key, &owner).await?;
    let _guard = app.transition(&headers).await?;
    sqlx::query("INSERT INTO applications(id,owner,state) VALUES(?,?,?)")
        .bind(&key)
        .bind(&owner)
        .bind(app.vault.encode(&owner, "application", &key, &value)?)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(public(&app, &headers, value).await?))
}
pub async fn get(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        public(&app, &headers, load(&app, &headers, &key).await?).await?,
    ))
}
pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let owner = app.auth(&headers).await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,state FROM applications WHERE owner=? ORDER BY rowid DESC")
            .bind(&owner)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    let mut values = Vec::new();
    for (id, row) in rows {
        values.push(
            public(
                &app,
                &headers,
                app.vault.decode(&owner, "application", &id, &row)?,
            )
            .await?,
        );
    }
    Ok(Json(json!(values)))
}
pub async fn revise(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Input>,
) -> ApiResult<Json<Value>> {
    let _permit = app.preparation(&headers).await?;
    let old = load(&app, &headers, &key).await?;
    let owner = app.auth(&headers).await?;
    // PDF extraction runs without any transition lock. Recheck immutable state afterwards.
    let mut value = prepare(&app, input, &key, &owner).await?;
    let _guard = app.transition(&headers).await?;
    let current = load(&app, &headers, &key).await?;
    if current != old {
        return Err(conflict(
            "Application changed during PDF preparation. Refresh and retry.",
        ));
    }
    if !old["attempted_at"].is_null() || crate::tracking::is_applied(&old) {
        return Err(conflict(
            "This application was sent or marked as applied. Its documents are immutable.",
        ));
    }
    if let Some(run) = old["run"].as_str() {
        let saved = app.saved(&headers, run).await?;
        if ["submitting", "completed", "submitted-unconfirmed"]
            .contains(&saved["status"].as_str().unwrap_or(""))
        {
            return Err(conflict("Submission already attempted."));
        }
        if let Ok(job) = app.owned(&headers, run, None).await
            && ["starting", "running", "paused", "review"].contains(
                &job.worker.state.lock().await["status"]
                    .as_str()
                    .unwrap_or(""),
            )
        {
            job.worker.call(json!({"op":"cancel"})).await?;
        }
    }
    if let Some(tracking) = old.get("tracking") {
        value["tracking"] = tracking.clone();
    }
    save(&app, &value).await?;
    // The old run still holds the previous answers; nothing refers to it after the save.
    if let Some(run) = old["run"].as_str() {
        forget(&app, run).await?;
    }
    Ok(Json(public(&app, &headers, value).await?))
}
async fn forget(app: &App, run: &str) -> ApiResult<()> {
    sqlx::query("DELETE FROM runs WHERE id=?")
        .bind(run)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    app.jobs.lock().await.remove(run);
    if let Err(e) = tokio::fs::remove_file(app.data_dir.join(format!("{run}.png"))).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(internal(e));
    }
    Ok(())
}
pub async fn document(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((key, which)): Path<(String, String)>,
) -> ApiResult<Response> {
    let value = load(&app, &headers, &key).await?;
    let (mime, filename, bytes) = match which.as_str() {
        "cv" => ("application/pdf", "cv.pdf", base64::engine::general_purpose::STANDARD.decode(value["input"]["cv_base64"].as_str().unwrap()).map_err(internal)?),
        "cover" => ("text/plain; charset=utf-8", "cover.txt", value["input"]["cover"].as_str().unwrap().as_bytes().to_vec()),
        "pack" => ("application/json", "application-pack.json", serde_json::to_vec_pretty(&json!({"synthetic_only":!app.local_mode,"job_url":value["input"]["job_url"],"filename":value["input"]["filename"],"cv_base64":value["input"]["cv_base64"],"cover":value["input"]["cover"],"answers":value["input"]["answers"],"fields":value["input"]["fields"],"hash":value["hash"],"permission":value["permission"]})).map_err(internal)?),
        "receipt" => ("application/json", "receipt.json", serde_json::to_vec_pretty(&public(&app,&headers,value).await?["receipt"]).map_err(internal)?),
        _ => return Err((StatusCode::NOT_FOUND,"Document unavailable.")),
    };
    Ok((
        [
            ("content-type", mime),
            (
                "content-disposition",
                &format!("attachment; filename={filename}"),
            ),
        ],
        bytes,
    )
        .into_response())
}
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let _guard = app.transition(&headers).await?;
    let value = load(&app, &headers, &key).await?;
    crate::terminal_context::remove_application(&app, &app.auth(&headers).await?, &key)?;
    if let Some(run) = value["run"].as_str() {
        if let Ok(job) = app.owned(&headers, run, None).await
            && ["starting", "running", "paused", "review"].contains(
                &job.worker.state.lock().await["status"]
                    .as_str()
                    .unwrap_or(""),
            )
        {
            job.worker.call(json!({"op":"cancel"})).await?;
        }
        forget(&app, run).await?;
    }
    sqlx::query("DELETE FROM applications WHERE id=?")
        .bind(key)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
