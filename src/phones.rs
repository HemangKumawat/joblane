use crate::state::{ApiResult, App, id, internal, now};
use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    serve::ListenerExt,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

const PAIR_TTL: u64 = 120;
const SESSION_TTL: u64 = 30 * 86400;
const COOKIE: &str = "__Host-joblane_phone=";
#[derive(Clone)]
pub struct PhoneListener;
pub struct Config {
    pub origin: String,
    pub bind: SocketAddr,
    // None: plain HTTP on loopback behind the owner's tailnet-only HTTPS proxy (`tailscale serve`).
    pub tls: Option<(String, String)>,
}
impl Config {
    pub fn load(local_port: u16) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let Ok(mut origin) = std::env::var("JOBLANE_PHONE_ORIGIN") else {
            return Ok(None);
        };
        // `tailscale serve` prints the address with a trailing slash; accept that copy.
        if origin.ends_with('/') {
            origin.pop();
        }
        let url = reqwest::Url::parse(&origin)?;
        let bind: SocketAddr = std::env::var("JOBLANE_PHONE_BIND")?.parse()?;
        let tls = match (
            std::env::var("JOBLANE_PHONE_TLS_CERT"),
            std::env::var("JOBLANE_PHONE_TLS_KEY"),
        ) {
            (Ok(cert), Ok(key)) => Some((cert, key)),
            (Err(_), Err(_)) => None,
            _ => return Err("Set both JOBLANE_PHONE_TLS_CERT and JOBLANE_PHONE_TLS_KEY, or neither behind tailscale serve".into()),
        };
        let private = match bind.ip() {
            IpAddr::V4(ip) => {
                ip.is_loopback()
                    || ip.is_private()
                    || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
            }
            IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00 == 0xfc00),
        };
        if !private
            || bind.port() < 9999
            || [local_port, local_port + 1].contains(&bind.port())
            || url.scheme() != "https"
            || url.host_str().is_none()
            || url.origin().ascii_serialization() != origin
            || match &tls {
                Some(_) => url.port_or_known_default() != Some(bind.port()),
                // Unencrypted HTTP never leaves this computer.
                None => !bind.ip().is_loopback(),
            }
        {
            return Err("Phone access needs an exact HTTPS origin and an explicit private interface:port >=9999, separate from the local ports; without certificate files, bind 127.0.0.1 behind tailscale serve".into());
        }
        if tls.as_ref().is_some_and(|(cert, key)| {
            !std::path::Path::new(cert).is_absolute() || !std::path::Path::new(key).is_absolute()
        }) {
            return Err("Phone certificate/key paths must be absolute".into());
        }
        Ok(Some(Self { origin, bind, tls }))
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct Phone {
    id: String,
    name: String,
    created: u64,
    expires: u64,
    #[serde(default)]
    proof: String,
}
struct Pending {
    digest: String,
    expires: u64,
}
#[derive(Default)]
pub struct Phones {
    task: Option<tokio::task::JoinHandle<()>>,
    active: bool,
    failure: Option<&'static str>,
    pending: Option<Pending>,
    sessions: HashMap<String, Phone>,
    failures: u32,
    window: u64,
}
impl Phones {
    pub fn enabled(&self) -> bool {
        self.active && self.task.as_ref().is_some_and(|t| !t.is_finished())
    }
    fn consume(&mut self, token: &str, timestamp: u64) -> bool {
        if !self.pending.as_ref().is_some_and(|p| {
            p.expires > timestamp && p.digest == crate::applications::hash(token.as_bytes())
        }) {
            return false;
        }
        self.pending.take();
        true
    }
    pub fn stop(&mut self) {
        self.active = false;
        self.pending = None;
    }
}
pub async fn listen(app: Arc<App>) {
    let Some(config) = app.phone_config.as_ref() else {
        return;
    };
    // Reserve once at startup, even while access is off. Never retry a compromised port later.
    let listener = match tokio::net::TcpListener::bind(config.bind).await {
        Ok(listener) => listener,
        Err(error) => {
            let message = if error.kind() == std::io::ErrorKind::AddrInUse {
                "Another program holds the phone port. Stop it and restart Joblane before enabling phone access."
            } else {
                "Cannot reserve the phone port. Check its address and restart Joblane."
            };
            app.phones.lock().await.failure = Some(message);
            eprintln!("{message} {error}");
            return;
        }
    };
    let router = crate::routes::router(app.clone())
        .layer(Extension(PhoneListener))
        .into_make_service_with_connect_info::<SocketAddr>();
    let task = match &config.tls {
        Some((cert, key)) => {
            let listener = match crate::transport::https(listener, cert, key) {
                Ok(listener) => listener,
                Err(error) => {
                    app.phones.lock().await.failure =
                        Some("Phone TLS setup failed. Check the certificate and restart Joblane.");
                    eprintln!("Phone TLS setup failed: {error}");
                    return;
                }
            };
            tokio::spawn(async move {
                if let Err(error) = axum::serve(listener.tap_io(|_| {}), router).await {
                    eprintln!("Phone listener failed: {error}");
                }
            })
        }
        None => tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                eprintln!("Phone listener failed: {error}");
            }
        }),
    };
    app.phones.lock().await.task = Some(task);
}
pub fn is_phone(headers: &HeaderMap) -> bool {
    headers.get("x-joblane-phone").is_some_and(|v| v == "1")
}
fn digest(headers: &HeaderMap) -> String {
    let cookie = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    crate::applications::hash(
        cookie
            .split(';')
            .find_map(|p| p.trim().strip_prefix(COOKIE))
            .unwrap_or("")
            .as_bytes(),
    )
}
pub async fn authorize(app: &App, headers: &HeaderMap) -> ApiResult<()> {
    authorized(app, headers, true).await
}
pub async fn authorize_cookie(app: &App, headers: &HeaderMap) -> ApiResult<()> {
    authorized(app, headers, false).await
}
async fn authorized(app: &App, headers: &HeaderMap, require_proof: bool) -> ApiResult<()> {
    let phones = app.phones.lock().await;
    let proof = headers
        .get("x-joblane-phone-proof")
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            headers
                .get("sec-websocket-protocol")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    v.split(',')
                        .find_map(|p| p.trim().strip_prefix("joblanephone."))
                })
        });
    if phones.enabled()
        && phones.sessions.get(&digest(headers)).is_some_and(|p| {
            p.expires > now()
                && (!require_proof
                    || proof.is_some_and(|v| {
                        !v.is_empty() && crate::applications::hash(v.as_bytes()) == p.proof
                    }))
        })
    {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            "Pair this phone from laptop Settings.",
        ))
    }
}
pub async fn restore(app: &App) -> ApiResult<()> {
    if !app.local_mode {
        return Ok(());
    }
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT digest,record FROM phones")
        .fetch_all(&app.db)
        .await
        .map_err(internal)?;
    let mut phones = app.phones.lock().await;
    for (digest, record) in rows {
        let phone: Phone =
            serde_json::from_value(app.vault.decode("local", "phone", &digest, &record)?)
                .map_err(internal)?;
        if phone.expires > now() {
            phones.sessions.insert(digest, phone);
        } else {
            sqlx::query("DELETE FROM phones WHERE digest=?")
                .bind(&digest)
                .execute(&app.db)
                .await
                .map_err(internal)?;
        }
    }
    if phones.sessions.len() > 16 {
        return Err(internal("Too many saved phones"));
    }
    Ok(())
}
pub async fn forget(app: &App) -> ApiResult<()> {
    let mut phones = app.phones.lock().await;
    sqlx::query("DELETE FROM phones")
        .execute(&app.db)
        .await
        .map_err(internal)?;
    phones.stop();
    phones.sessions.clear();
    Ok(())
}
fn laptop(app: &App, request: &Request) -> ApiResult<()> {
    if !app.local_mode || is_phone(request.headers()) || !app.local_authorized(request.headers()) {
        return Err((StatusCode::FORBIDDEN, "Manage phone access on the laptop."));
    }
    Ok(())
}
pub async fn manage(State(app): State<Arc<App>>, request: Request) -> ApiResult<Json<Value>> {
    laptop(&app, &request)?;
    let action = request
        .uri()
        .path()
        .strip_prefix("/api/phones")
        .unwrap_or("");
    if request.method() == "POST" && action == "/disable" {
        forget(&app).await?;
    }
    let mut phones = app.phones.lock().await;
    if request.method() == "POST" && action == "/enable" && !phones.enabled() {
        app.phone_config.as_ref().ok_or((StatusCode::BAD_REQUEST, "Configure a trusted HTTPS certificate and private address first; see the phone setup guide."))?;
        if !phones.task.as_ref().is_some_and(|t| !t.is_finished()) {
            return Err((
                StatusCode::CONFLICT,
                phones
                    .failure
                    .unwrap_or("Phone port is unavailable. Restart Joblane."),
            ));
        }
        phones.active = true;
    }
    if request.method() == "POST" && action == "/pair" {
        if !phones.enabled() {
            return Err((StatusCode::CONFLICT, "Turn on phone access first."));
        }
        if phones
            .sessions
            .values()
            .filter(|p| p.expires > now())
            .count()
            >= 16
        {
            return Err((StatusCode::CONFLICT, "Revoke a phone first (16 maximum)."));
        }
        let token = format!("{}{}", id(), id());
        let expires = now() + PAIR_TTL;
        let url = format!(
            "{}/pair#{}",
            app.phone_config.as_ref().unwrap().origin,
            token
        );
        let qr = qr_svg(&url)?;
        phones.pending = Some(Pending {
            digest: crate::applications::hash(token.as_bytes()),
            expires,
        });
        return Ok(Json(json!({"url":url,"qr":qr,"expires":expires})));
    }
    if request.method() == "DELETE" {
        let phone_id = action.strip_prefix('/').unwrap_or("");
        if let Some(key) = phones
            .sessions
            .iter()
            .find(|(_, p)| p.id == phone_id)
            .map(|(k, _)| k.clone())
        {
            sqlx::query("DELETE FROM phones WHERE digest=?")
                .bind(&key)
                .execute(&app.db)
                .await
                .map_err(internal)?;
            phones.sessions.remove(&key);
        }
    }
    let paired: Vec<_> = phones
        .sessions
        .values()
        .filter(|p| p.expires > now())
        .map(|p| json!({"id":p.id,"name":p.name,"created":p.created,"expires":p.expires}))
        .collect();
    Ok(Json(
        json!({"enabled":phones.enabled(),"configured":app.phone_config.is_some(),"phones":paired}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    token: String,
    name: String,
}
pub async fn pair(State(app): State<Arc<App>>, Json(body): Json<Pair>) -> ApiResult<Response> {
    if body.token.len() != 72
        || body.name.trim().is_empty()
        || body.name.chars().count() > 64
        || body.name.chars().any(char::is_control)
    {
        return Err((StatusCode::BAD_REQUEST, "Invalid pairing request."));
    }
    let mut phones = app.phones.lock().await;
    // A valid code always wins: only failures count, so other devices cannot lock the owner out.
    if !phones.enabled() || !phones.consume(&body.token, now()) {
        if now().saturating_sub(phones.window) >= 60 {
            phones.window = now();
            phones.failures = 0;
        }
        phones.failures += 1;
        return Err(if phones.failures > 20 {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "Pairing is busy. Retry in one minute.",
            )
        } else {
            (
                StatusCode::UNAUTHORIZED,
                "Pairing code expired or used. Create a new code on the laptop.",
            )
        });
    }
    let token = format!("{}{}", id(), id());
    let digest = crate::applications::hash(token.as_bytes());
    let proof = format!("{}{}", id(), id());
    let phone = Phone {
        id: id(),
        name: body.name.trim().into(),
        created: now(),
        expires: now() + SESSION_TTL,
        proof: crate::applications::hash(proof.as_bytes()),
    };
    let record = app.vault.encode(
        "local",
        "phone",
        &digest,
        &serde_json::to_value(&phone).map_err(internal)?,
    )?;
    // Expired rows never accumulate or count towards the cap.
    let expired: Vec<_> = phones
        .sessions
        .iter()
        .filter(|(_, p)| p.expires <= now())
        .map(|(k, _)| k.clone())
        .collect();
    for key in expired {
        sqlx::query("DELETE FROM phones WHERE digest=?")
            .bind(&key)
            .execute(&app.db)
            .await
            .map_err(internal)?;
        phones.sessions.remove(&key);
    }
    sqlx::query("INSERT INTO phones VALUES(?,?)")
        .bind(&digest)
        .bind(record)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    phones.sessions.insert(digest, phone);
    Ok((
        [(
            "set-cookie",
            format!(
                "{COOKIE}{token}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL}"
            ),
        )],
        Json(json!({"paired":true,"proof":proof})),
    )
        .into_response())
}
fn qr_svg(text: &str) -> ApiResult<String> {
    let qr =
        qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).map_err(internal)?;
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{},{}h1v1h-1z", x + 4, y + 4));
            }
        }
    }
    Ok(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {0} {0}'><rect width='100%' height='100%' fill='white'/><path d='{path}' fill='black'/></svg>",
        qr.size() + 8
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing_is_single_use_and_expires_at_deadline() {
        let mut phones = Phones::default();
        let pending = || Pending {
            digest: crate::applications::hash(b"secret"),
            expires: 120,
        };
        phones.pending = Some(pending());
        assert!(!phones.consume("wrong", 1));
        assert!(!phones.consume("secret", 120));
        assert!(!phones.consume("secret", 121));
        phones.pending = Some(pending());
        assert!(phones.consume("secret", 119));
        assert!(!phones.consume("secret", 119));
        phones.pending = Some(pending());
        phones.stop();
        assert!(!phones.consume("secret", 1));
        assert!(
            qr_svg("https://example.invalid/pair#test")
                .unwrap()
                .contains("<svg")
        );
    }
}
