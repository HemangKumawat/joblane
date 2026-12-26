use crate::{
    accounts, api, application_flow, applications, lifecycle, privacy, state::App, terminal,
};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{get, post},
};
use std::sync::Arc;
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route(
            "/session.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/session.js"),
                )
            }),
        )
        .route(
            "/phone-help",
            get(|| async {
                (
                    [("content-type", "text/plain; charset=utf-8")],
                    include_str!("ui/phone-help.txt"),
                )
            }),
        )
        .route(
            "/icon-192.png",
            get(|| async {
                (
                    [("content-type", "image/png")],
                    base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        include_str!("ui/icon-192.txt"),
                    )
                    .expect("embedded icon"),
                )
            }),
        )
        .route(
            "/icon-512.png",
            get(|| async {
                (
                    [("content-type", "image/png")],
                    base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        include_str!("ui/icon-512.txt"),
                    )
                    .expect("embedded icon"),
                )
            }),
        )
        .route("/api/phones", get(crate::phones::manage))
        .route(
            "/api/phones/{action}",
            post(crate::phones::manage).delete(crate::phones::manage),
        )
        .route("/api/phone-pair", post(crate::phones::pair))
        .route(
            "/phones.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/phones.js"),
                )
            }),
        )
        .route(
            "/manifest.webmanifest",
            get(|| async {
                (
                    [("content-type", "application/manifest+json")],
                    include_str!("ui/manifest.webmanifest"),
                )
            }),
        )
        .route(
            "/sw.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/sw.js"),
                )
            }),
        )
        .route("/", get(crate::support::page))
        .route("/settings", get(crate::support::page))
        .route("/workspace-terminal", get(crate::support::page))
        .route("/applications", get(crate::support::page))
        .route("/find-jobs", get(crate::discover::page))
        .route(
            "/api/discover/settings",
            get(crate::discover::settings).post(crate::discover::save_settings),
        )
        .route("/api/discover/search", get(crate::discover::search))
        .route(
            "/discover.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/discover.js"),
                )
            }),
        )
        .route(
            "/reply.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/reply.js"),
                )
            }),
        )
        .route(
            "/applications.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/applications.js"),
                )
            }),
        )
        .route(
            "/connections.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/connections.js"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async { ([("content-type", "text/css")], include_str!("ui/app.css")) }),
        )
        .route(
            "/api/session",
            post(accounts::login)
                .get(accounts::session)
                .delete(accounts::logout),
        )
        .route("/api/account/export", get(privacy::export))
        .route("/api/account", axum::routing::delete(privacy::delete))
        .route("/api/account/password", post(accounts::password))
        .route("/api/account/revoke", post(accounts::logout))
        .route("/api/privacy", get(privacy::notice))
        .route("/privacy", get(crate::support::page))
        .route(
            "/account.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("ui/account.js"),
                )
            }),
        )
        .route("/api/jobs", post(api::create).get(api::list))
        .route("/api/keys", get(terminal::api))
        .route("/api/update-check", post(crate::updates::check))
        .route(
            "/api/lifecycle",
            get(lifecycle::status).post(lifecycle::stop),
        )
        .route(
            "/api/keys/{provider}",
            post(terminal::api).delete(terminal::api),
        )
        .route("/api/ai", post(terminal::api))
        .route("/api/ai/stop", post(terminal::api))
        .route("/api/terminal/facts", get(crate::terminal_context::facts))
        .route(
            "/api/applications/{key}/terminal",
            post(crate::terminal_context::prepare),
        )
        .route("/terminal/", get(terminal::page))
        .route("/terminal/{asset}", get(terminal::page))
        .route("/terminal/ws", get(terminal::websocket))
        .route("/api/jobs/{job}", get(api::status))
        .route("/api/jobs/{job}/cancel", post(api::cancel))
        .route("/api/jobs/{job}/pack", get(api::pack))
        .route("/api/jobs/{job}/confirmation", get(api::confirmation))
        .route(
            "/api/jobs/{job}/pages/{page}/{action}",
            get(api::frame).post(api::control),
        )
        .merge(
            Router::new()
                .route(
                    "/api/saved-jobs",
                    get(crate::discover::saved_list).post(crate::discover::save_job),
                )
                .route(
                    "/api/saved-jobs/{key}",
                    get(crate::discover::saved_get).delete(crate::discover::saved_delete),
                )
                .route(
                    "/api/saved-jobs/{key}/status",
                    post(crate::discover::saved_status),
                )
                .route(
                    "/api/profile",
                    get(crate::profile::get).put(crate::profile::put),
                )
                .route(
                    "/api/applications",
                    post(applications::create).get(applications::list),
                )
                .route(
                    "/api/applications/{key}",
                    get(applications::get)
                        .put(applications::revise)
                        .delete(applications::delete),
                )
                .route("/api/applications/{key}/fill", post(application_flow::fill))
                .route(
                    "/api/applications/{key}/approve",
                    post(application_flow::approve),
                )
                .route("/api/applications/{key}/send", post(application_flow::send))
                .route(
                    "/api/applications/{key}/draft",
                    post(crate::application_drafts::draft),
                )
                .route(
                    "/api/applications/{key}/applied",
                    post(crate::tracking::applied),
                )
                .route(
                    "/api/applications/{key}/tracking",
                    post(crate::tracking::update),
                )
                .route(
                    "/api/applications/{key}/preview",
                    get(application_flow::preview),
                )
                .route(
                    "/api/applications/{key}/tailor",
                    post(application_flow::tailor),
                )
                .route(
                    "/api/applications/{key}/documents/{which}",
                    get(applications::document),
                )
                .layer(DefaultBodyLimit::max(2_900_000)),
        )
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            crate::security::security,
        ))
        .with_state(app.clone())
}
