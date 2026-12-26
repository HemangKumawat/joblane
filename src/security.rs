use crate::state::App;
use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::sync::Arc;
pub async fn security(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    let terminal_page = req.uri().path().starts_with("/terminal/");
    let phone = req
        .extensions()
        .get::<crate::phones::PhoneListener>()
        .is_some();
    // Listener identity comes from the server, never a request header.
    req.headers_mut().remove("x-joblane-phone");
    if phone {
        req.headers_mut()
            .insert("x-joblane-phone", HeaderValue::from_static("1"));
    }
    if phone && !app.phones.lock().await.enabled() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"),
             ("content-security-policy", "default-src 'none'; frame-ancestors 'none'")],
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Phone access is off</title><p>Phone access is off. Turn it on in Joblane on your laptop.</p></html>",
        ).into_response();
    }
    let origin = if phone {
        app.phone_config
            .as_ref()
            .map(|c| c.origin.as_str())
            .unwrap_or("")
    } else {
        &app.origin
    };
    let scheme = origin.split_once("://").map(|p| p.0).unwrap_or("");
    let accepts = |v: &str| {
        if phone {
            v == origin
        } else {
            app.accepts_origin(v)
        }
    };
    let host_ok = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| accepts(&format!("{scheme}://{v}")));
    let origin_ok = req
        .headers()
        .get("origin")
        .map(|v| v.to_str().ok().is_some_and(accepts))
        .unwrap_or(req.method() == "GET" || req.method() == "HEAD");
    // Fetch Metadata isolation: same-origin, typed/bookmarked ("none") and legacy requests pass.
    // Other sites, including sibling ports on this hostname, may only open a UI page with a
    // top-level GET. Their subrequests are refused even when the browser attaches the cookie.
    // (Scoped block: the header borrow must not live across the await below.)
    let fetch_ok = {
        let fetch = |name| req.headers().get(name).and_then(|v| v.to_str().ok());
        match fetch("sec-fetch-site") {
            None | Some("same-origin") | Some("none") => true,
            _ => {
                req.method() == "GET"
                    && fetch("sec-fetch-mode") == Some("navigate")
                    && fetch("sec-fetch-dest") == Some("document")
                    && [
                        "/",
                        "/applications",
                        "/find-jobs",
                        "/settings",
                        "/workspace-terminal",
                        "/privacy",
                    ]
                    .contains(&req.uri().path())
            }
        }
    };
    let mut response = if !host_ok || !origin_ok || !fetch_ok {
        StatusCode::FORBIDDEN.into_response()
    } else if phone && ["/pair", "/pair.js", "/api/phone-pair"].contains(&req.uri().path()) {
        let enabled = app.phones.lock().await.enabled();
        if !enabled {
            StatusCode::UNAUTHORIZED.into_response()
        } else if req.uri().path() == "/api/phone-pair" && req.method() == "POST" {
            next.run(req).await
        } else if req.uri().path() == "/pair"
            && req.method() == "GET"
            && req.uri().query().is_none()
        {
            axum::response::Html(include_str!("ui/pair.html")).into_response()
        } else if req.uri().path() == "/pair.js" && req.method() == "GET" {
            (
                [("content-type", "text/javascript")],
                include_str!("ui/pair.js"),
            )
                .into_response()
        } else {
            StatusCode::UNAUTHORIZED.into_response()
        }
    } else if phone
        && (req.uri().path().starts_with("/api/phones")
            || req.uri().path().starts_with("/api/lifecycle")
            || req.uri().path() == "/api/update-check"
            || req.uri().path() == "/api/phone-pair")
    {
        StatusCode::FORBIDDEN.into_response()
    } else if phone
        && (if req.method() == "GET"
            && !req.uri().path().starts_with("/api/")
            && req.uri().path() != "/terminal/ws"
        {
            crate::phones::authorize_cookie(&app, req.headers()).await
        } else {
            crate::phones::authorize(&app, req.headers()).await
        })
        .is_err()
    {
        StatusCode::UNAUTHORIZED.into_response()
    } else if !phone && req.uri().path() == "/api/phone-pair" {
        StatusCode::FORBIDDEN.into_response()
    } else if terminal_page && req.uri().query().is_some() {
        StatusCode::BAD_REQUEST.into_response()
    } else if !phone
        && app.local_mode
        && req.method() == "GET"
        && req.uri().path() == "/"
        && app.local_launch(req.uri().query().unwrap_or(""))
    {
        let mut response =
            axum::response::Redirect::to(&format!("/#local={}", app.launch_token)).into_response();
        response.headers_mut().insert(
            "set-cookie",
            HeaderValue::from_str(&app.local_set_cookie()).unwrap(),
        );
        response
    } else if !phone
        && app.local_mode
        && req.method() == "GET"
        && req.uri().path() == "/api/lifecycle/hello"
    {
        // Unauthenticated ownership proof for the lifecycle CLI; it reveals no credential.
        crate::applications::hash(
            format!("{}:{}", app.instance, req.uri().query().unwrap_or("")).as_bytes(),
        )
        .into_response()
    } else if !phone
        && app.local_mode
        && !(app.local_authorized(req.headers())
            || req.method() == "GET"
                && !req.uri().path().starts_with("/api/")
                && req.uri().path() != "/terminal/ws"
                && app.local_cookie_authorized(req.headers()))
    {
        // Cookies end with the process: after a restart, point the open tab at the new launch URL.
        (
            StatusCode::UNAUTHORIZED,
            "Open the launch URL printed by Joblane on startup.",
        )
            .into_response()
    } else {
        next.run(req).await
    };
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        (
            "content-security-policy",
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    if phone || app.origin.starts_with("https://") {
        response.headers_mut().insert(
            "strict-transport-security",
            HeaderValue::from_static("max-age=86400"),
        );
    }
    response.headers_mut().insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    if terminal_page {
        response
            .headers_mut()
            .insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        response.headers_mut().insert("content-security-policy",HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; worker-src 'self' blob:; img-src 'self' data: blob:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'"));
    }
    response
}
