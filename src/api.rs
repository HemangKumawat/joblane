use crate::{
    state::{ApiResult, App, Job, id, internal},
    worker::Worker,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    scenario: String,
}
pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Create>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    let owner = app.auth(&headers).await?;
    if !crate::fixtures::SCENARIOS.contains(&body.scenario.as_str()) {
        return Err((StatusCode::BAD_REQUEST, "Choose an owned test fixture."));
    }
    let jobs = app.jobs.lock().await;
    let (mut active, mut mine) = (0, 0);
    for job in jobs.values() {
        let state = job.worker.state.lock().await;
        if ["starting", "running", "paused", "review", "submitting"]
            .contains(&state["status"].as_str().unwrap_or(""))
        {
            active += 1;
            mine += usize::from(job.owner == owner);
        }
    }
    // A per-account share keeps one person from taking the other's browser slots.
    if mine >= 2 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Two of your test runs are active. Cancel one before starting another.",
        ));
    }
    if active >= 4 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Four test runs are active. Cancel one before starting another.",
        ));
    }
    // The two invited owners each have two slots; their transition locks reserve that share.
    drop(jobs);
    let job_id = id();
    let page = id();
    let worker = Worker::spawn(&app, &job_id, &page, &owner, &body.scenario, None).await?;
    app.jobs.lock().await.insert(
        job_id.clone(),
        Arc::new(Job {
            owner,
            page: page.clone(),
            worker,
        }),
    );
    Ok(Json(json!({"id":job_id,"page":page})))
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let owner = app.auth(&headers).await?;
    let values: Vec<(String, String)> =
        sqlx::query_as("SELECT id,state FROM runs WHERE owner=? ORDER BY rowid DESC LIMIT 50")
            .bind(&owner)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    let values: Result<Vec<Value>, _> = values
        .iter()
        .map(|(id, raw)| app.vault.decode(&owner, "run", id, raw))
        .collect();
    Ok(Json(json!(values?)))
}

pub async fn status(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(app.saved(&headers, &job).await?))
}

pub async fn cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> ApiResult<Json<Value>> {
    // Serialized with application Send: a cancel landing between Send's checks and its click
    // would otherwise leave an unsent application marked submitted-unconfirmed.
    let _guard = app.transition(&headers).await?;
    let job = app.owned(&headers, &job, None).await?;
    if ["starting", "running", "paused", "review"].contains(
        &job.worker.state.lock().await["status"]
            .as_str()
            .unwrap_or(""),
    ) {
        job.worker.call(json!({"op":"cancel"})).await?;
    }
    Ok(Json(json!({"ok":true})))
}

pub async fn frame(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((job, page, action)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let job = app.owned(&headers, &job, Some(&page)).await?;
    let state = job.worker.state.lock().await;
    if state["status"] != "paused" || state["blocked"] == true {
        return Err((StatusCode::CONFLICT, "This run has no active human page."));
    }
    drop(state);
    if action != "frame" || query.len() != 1 {
        return Err((StatusCode::BAD_REQUEST, "Invalid page request."));
    }
    let view = query
        .get("view")
        .ok_or((StatusCode::BAD_REQUEST, "Connect the viewer first."))?;
    Ok(Json(
        job.worker
            .call(json!({"op":"frame","page":page,"view":view}))
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    view: Option<String>,
    input: Option<Value>,
}

pub async fn control(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((job, page, action)): Path<(String, String, String)>,
    Json(body): Json<Control>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    let job = app.owned(&headers, &job, Some(&page)).await?;
    let state = job.worker.state.lock().await;
    if state["status"] != "paused" || state["blocked"] == true {
        return Err((StatusCode::CONFLICT, "This run has no active human page."));
    }
    drop(state);
    if !["connect", "disconnect", "input", "resume"].contains(&action.as_str()) {
        return Err((StatusCode::BAD_REQUEST, "Invalid page action."));
    }
    let view = if action == "connect" {
        Some(id())
    } else {
        body.view
    };
    let value = job
        .worker
        .call(json!({"op":action,"page":page,"view":view,"input":body.input}))
        .await?;
    Ok(Json(value))
}

pub async fn pack(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> ApiResult<Response> {
    let state = app.saved(&headers, &job).await?;
    if state["scenario"] == "application" {
        return Err((
            StatusCode::CONFLICT,
            "Download this person's exact pack from the Applications screen.",
        ));
    }
    let body = format!(
        "Joblane SYNTHETIC TEST PACK\nName: Alex Example\nEmail: alex@example.invalid\nNo real application is authorized.\nOpen the owned form in your own browser: {}/fixture/{}?run={}\nRemote cookies and verification codes are not exported.\n",
        app.fixture_origin,
        state["scenario"].as_str().unwrap_or("none"),
        job
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=joblane-test-pack.txt",
            ),
        ],
        body,
    )
        .into_response())
}

pub async fn confirmation(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> ApiResult<Response> {
    let state = app.saved(&headers, &job).await?;
    if state["status"] != "completed" {
        return Err((StatusCode::NOT_FOUND, "No confirmed submission screenshot."));
    }
    // Look up the authorized stored ID, never join an untrusted request path.
    let id = state["id"]
        .as_str()
        .ok_or_else(|| internal("Missing run id"))?;
    let owner = app.auth(&headers).await?;
    let bytes = tokio::fs::read(app.data_dir.join(format!("{id}.png")))
        .await
        .map_err(internal)?;
    Ok((
        [(header::CONTENT_TYPE, "image/png")],
        app.vault.decrypt_file(&owner, id, &bytes)?,
    )
        .into_response())
}
