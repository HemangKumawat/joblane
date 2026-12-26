use crate::state::{ApiResult, App, Session, id, internal, now};
use axum::{
    Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, num::NonZeroU32, sync::Arc};

const ITERATIONS: u32 = 600_000;
pub fn password_hash(password: &str) -> Result<String, &'static str> {
    let mut salt = [0; 16];
    let mut hash = [0; 32];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| "Password salt failed")?;
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(ITERATIONS).unwrap(),
        &salt,
        password.as_bytes(),
        &mut hash,
    );
    Ok(format!(
        "pbkdf2-sha256${ITERATIONS}${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(hash)
    ))
}
fn verify(password: &str, encoded: &str) -> bool {
    let p: Vec<_> = encoded.split('$').collect();
    if p.len() != 4 || p[0] != "pbkdf2-sha256" || p[1] != ITERATIONS.to_string() {
        return false;
    }
    let (Ok(salt), Ok(hash)) = (STANDARD.decode(p[2]), STANDARD.decode(p[3])) else {
        return false;
    };
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(ITERATIONS).unwrap(),
        &salt,
        password.as_bytes(),
        &hash,
    )
    .is_ok()
}
pub async fn initialize(
    app: &App,
    connection: &mut sqlx::SqliteConnection,
) -> Result<(), Box<dyn std::error::Error>> {
    let mode = if app.local_mode { "local" } else { "multi" };
    let previous: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name='mode'")
            .fetch_optional(&mut *connection)
            .await?;
    // Existing invite databases must never silently become an unauthenticated workspace.
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM accounts")
        .fetch_one(&mut *connection)
        .await?;
    if previous.as_deref().is_some_and(|v| v != mode)
        || (previous.is_none() && accounts > 0 && app.local_mode)
    {
        return Err("Use a separate state folder when changing local/multi mode".into());
    }
    let initialized: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name='accounts-initialized'")
            .fetch_optional(&mut *connection)
            .await?;
    if initialized.is_some() || std::env::args().nth(1).as_deref() == Some("--restore") {
        // Databases created before the mode row keep the mode they are started in.
        sqlx::query("INSERT OR IGNORE INTO settings VALUES('mode',?)")
            .bind(mode)
            .execute(&mut *connection)
            .await?;
        return Ok(());
    }
    // Never bootstrap over restored/legacy data or recreate a deleted account on restart.
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM applications)+(SELECT count(*) FROM runs)",
    )
    .fetch_one(&mut *connection)
    .await?;
    if count != 0 {
        return Err(
            "Use a fresh state directory for account migration; legacy demo data is not reassigned"
                .into(),
        );
    }
    let users = if app.local_mode {
        vec!["local".into()]
    } else {
        crate::runtime::invited(app.test_accounts)
    };
    if !app.local_mode
        && (users.is_empty()
            || users.len() > 2
            || users.iter().collect::<std::collections::HashSet<_>>().len() != users.len()
            || users
                .iter()
                .any(|u| !crate::runtime::valid_user(u) || u == "local"))
    {
        return Err(
            "Use one or two unique account names containing letters, numbers or underscores".into(),
        );
    }
    let mut invites = serde_json::Map::new();
    for user in users {
        let password = if app.local_mode {
            String::new()
        } else {
            format!("{}{}", id().replace('-', ""), &id()[..8])
        };
        let hash = if app.local_mode {
            String::new()
        } else {
            password_hash(&password)?
        };
        sqlx::query("INSERT INTO accounts VALUES(?,?,?)")
            .bind(&user)
            .bind(hash)
            .bind(now() as i64)
            .execute(&mut *connection)
            .await?;
        app.vault.ensure(&user).map_err(|e| e.1)?;
        if !app.local_mode {
            invites.insert(user, json!(password));
        }
    }
    if !app.local_mode {
        crate::vault::write_private_new(
            &app.secrets_dir.join("invites.txt"),
            &serde_json::to_vec_pretty(&invites)?,
        )?;
    }
    sqlx::query("INSERT INTO settings VALUES('mode',?)")
        .bind(mode)
        .execute(&mut *connection)
        .await?;
    sqlx::query("INSERT INTO settings VALUES('accounts-initialized','1')")
        .execute(&mut *connection)
        .await?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    username: String,
    password: String,
}
async fn rate_limit(app: &App, name: &str, limit: i64) -> ApiResult<()> {
    let bucket = crate::applications::hash(name.as_bytes());
    let attempts: i64=sqlx::query_scalar("INSERT INTO login_limits VALUES(?,?,1) ON CONFLICT(bucket) DO UPDATE SET attempts=CASE WHEN since<? THEN 1 ELSE attempts+1 END,since=CASE WHEN since<? THEN excluded.since ELSE since END RETURNING attempts")
        .bind(bucket).bind(now() as i64).bind(now() as i64-60).bind(now() as i64-60).fetch_one(&app.db).await.map_err(internal)?;
    if attempts > limit {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Too many password attempts. Wait 60 seconds.",
        ));
    }
    Ok(())
}
pub async fn login(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(input): Json<Login>,
) -> ApiResult<Response> {
    if app.local_mode {
        return Err((
            StatusCode::BAD_REQUEST,
            "This local workspace needs no sign-in.",
        ));
    }
    if input.username.len() > 64 || input.password.len() > 1024 {
        return Err((StatusCode::BAD_REQUEST, "Invalid sign-in details."));
    }
    // Only the socket peer is trusted. X-Forwarded-For and user headers have no authority.
    for (name, limit) in [
        (format!("ip:{}", peer.ip()), 40),
        (format!("login:{}:{}", peer.ip(), input.username), 5),
    ] {
        rate_limit(&app, &name, limit).await?;
    }
    let permit = app.password_check(&input.username).await?;
    let encoded: Option<String> = sqlx::query_scalar("SELECT password FROM accounts WHERE name=?")
        .bind(&input.username)
        .fetch_optional(&app.db)
        .await
        .map_err(internal)?;
    let known = encoded.is_some();
    let hash = encoded.unwrap_or_else(|| app.dummy_password.clone());
    let verified_hash = hash.clone();
    let correct = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        verify(&input.password, &hash)
    })
    .await
    .map_err(internal)?;
    if !known || !correct {
        return Err((StatusCode::UNAUTHORIZED, "Sign-in failed."));
    }
    let user = input.username;
    sqlx::query("DELETE FROM login_limits WHERE bucket=?")
        .bind(crate::applications::hash(
            format!("login:{}:{}", peer.ip(), user).as_bytes(),
        ))
        .execute(&app.db)
        .await
        .map_err(internal)?;
    // Account deletion/revocation may have occurred during password verification.
    let lock = app.owner_lock(&user).await;
    let _guard = lock.lock().await;
    app.account_exists(&user).await?;
    let current_hash: Option<String> =
        sqlx::query_scalar("SELECT password FROM accounts WHERE name=?")
            .bind(&user)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?;
    if current_hash.as_deref() != Some(&verified_hash) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Sign-in details changed. Sign in again.",
        ));
    }
    let token = format!("{}{}", id(), id());
    let ttl = std::env::var("JOBLANE_SESSION_TTL")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(3600)
        .clamp(1, 86400);
    let mut sessions = app.sessions.lock().await;
    sessions.retain(|_, s| s.expires > now());
    if sessions.values().filter(|s| s.user == user).count() >= 5 {
        sessions.retain(|_, s| s.user != user);
    }
    sessions.insert(
        token.clone(),
        Session {
            user: user.clone(),
            expires: now() + ttl,
        },
    );
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "joblane_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={ttl}{}",
                app.secure_cookie()
            ),
        )],
        Json(json!({"user":user,"synthetic_only":!app.local_mode,"fixture_origin":app.fixture_origin})),
    )
        .into_response())
}
pub async fn session(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"user":app.auth(&headers).await?,"local_mode":app.local_mode,"phone":crate::phones::is_phone(&headers),"synthetic_only":!app.local_mode,"fixture_origin":app.fixture_origin}),
    ))
}
pub async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Response> {
    let user = app.auth(&headers).await?;
    let lock = app.owner_lock(&user).await;
    let _guard = lock.lock().await;
    app.revoke(&user).await?;
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "joblane_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{}",
                app.secure_cookie()
            ),
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Password {
    current: String,
    password: String,
}
pub async fn password(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<Password>,
) -> ApiResult<StatusCode> {
    let user = app.auth(&headers).await?;
    if app.local_mode {
        return Err((StatusCode::BAD_REQUEST, "Local mode has no password."));
    }
    if !(14..=1024).contains(&input.password.len()) || input.current.len() > 1024 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Choose a password of 14–1024 bytes.",
        ));
    }
    rate_limit(&app, &format!("password:{user}"), 5).await?;
    let permit = app.password_check(&user).await?;
    let encoded: String = sqlx::query_scalar("SELECT password FROM accounts WHERE name=?")
        .bind(&user)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    let verified_hash = encoded.clone();
    let hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if verify(&input.current, &encoded) {
            password_hash(&input.password).ok()
        } else {
            None
        }
    })
    .await
    .map_err(internal)?
    .ok_or((StatusCode::UNAUTHORIZED, "Current password rejected."))?;
    let lock = app.owner_lock(&user).await;
    let _guard = lock.lock().await;
    app.auth(&headers).await?;
    let current_hash: String = sqlx::query_scalar("SELECT password FROM accounts WHERE name=?")
        .bind(&user)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    if current_hash != verified_hash {
        return Err((StatusCode::UNAUTHORIZED, "Password changed. Sign in again."));
    }
    sqlx::query("UPDATE accounts SET password=? WHERE name=?")
        .bind(hash)
        .bind(&user)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    app.revoke(&user).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords_are_salted_and_verified() {
        let a = password_hash("synthetic password 123").unwrap();
        let b = password_hash("synthetic password 123").unwrap();
        assert_ne!(a, b);
        assert!(verify("synthetic password 123", &a));
        assert!(!verify("wrong", &a));
        assert!(!verify("x", "malformed"));
    }
}
