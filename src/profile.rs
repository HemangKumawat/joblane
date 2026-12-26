use crate::state::{ApiResult, App, internal};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Language {
    pub language: String,
    pub level: Cefr,
}
#[derive(Deserialize, Serialize)]
pub enum Cefr {
    A1,
    A2,
    B1,
    B2,
    C1,
    C2,
    #[serde(rename = "native")]
    Native,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    #[default]
    Unspecified,
    Yes,
    No,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkPermit {
    pub country: String,
    pub authorized_to_work: Answer,
    pub requires_sponsorship: Answer,
    // Profiles saved before this answer existed read as unspecified.
    #[serde(default)]
    pub eu_citizen: Answer,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub fields: crate::applications::Fields,
    pub confirmed_facts: String,
    pub languages: Vec<Language>,
    pub work_permit: WorkPermit,
    pub synthetic_only: bool,
}
impl Profile {
    fn validate(&self, local_mode: bool) -> ApiResult<()> {
        use crate::applications::bad;
        if !local_mode && !self.synthetic_only {
            return Err(bad("Multi-account profiles accept invented details only."));
        }
        let simple = |s: &str, max: usize| s.len() <= max && !s.chars().any(char::is_control);
        if !simple(&self.fields.name, 120)
            || !simple(&self.fields.email, 254)
            || (!self.fields.email.is_empty() && !self.fields.email.contains('@'))
            || !simple(&self.fields.phone, 80)
            || self.confirmed_facts.len() > 8000
            || self
                .confirmed_facts
                .chars()
                .any(|c| c.is_control() && c != '\n')
            || !simple(&self.work_permit.country, 120)
        {
            return Err(bad(
                "Check profile contacts and lengths; facts are limited to 8000 bytes and may contain line breaks but no tabs or other control characters.",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        let language_error = "Enter up to 12 languages once each, with a name up to 40 bytes and a CEFR level or native.";
        if self.languages.len() > 12 {
            return Err(bad(language_error));
        }
        for item in &self.languages {
            if item.language.trim().is_empty()
                || !simple(&item.language, 40)
                || !seen.insert(item.language.trim().to_lowercase())
            {
                return Err(bad(language_error));
            }
        }
        Ok(())
    }
}
pub async fn load(app: &App, owner: &str) -> ApiResult<Profile> {
    let raw: Option<String> = sqlx::query_scalar("SELECT state FROM profiles WHERE owner=?")
        .bind(owner)
        .fetch_optional(&app.db)
        .await
        .map_err(internal)?;
    match raw {
        Some(raw) => serde_json::from_value(app.vault.decode(owner, "profile", owner, &raw)?)
            .map_err(internal),
        None => Ok(Profile::default()),
    }
}
pub async fn get(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Profile>> {
    let owner = app.auth(&headers).await?;
    Ok(Json(load(&app, &owner).await?))
}
pub async fn put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(profile): Json<Profile>,
) -> ApiResult<Json<Profile>> {
    let _guard = app.transition(&headers).await?;
    let owner = app.auth(&headers).await?;
    profile.validate(app.local_mode)?;
    let value = serde_json::to_value(&profile).map_err(internal)?;
    sqlx::query("INSERT INTO profiles(owner,state) VALUES(?,?) ON CONFLICT(owner) DO UPDATE SET state=excluded.state")
        .bind(&owner)
        .bind(app.vault.encode(&owner, "profile", &owner, &value)?)
        .execute(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(profile))
}
pub async fn rows(app: &App) -> ApiResult<Vec<(String, String)>> {
    sqlx::query_as("SELECT owner,state FROM profiles")
        .fetch_all(&app.db)
        .await
        .map_err(internal)
}
pub async fn restore(
    app: &App,
    db: &mut sqlx::SqliteConnection,
    active: &[String],
    saved: Option<&Value>,
) -> ApiResult<()> {
    // Backups made before profiles existed legitimately have no profiles key.
    let rows: Vec<(String, String)> = match saved {
        Some(value) => serde_json::from_value(value.clone()).map_err(internal)?,
        None => vec![],
    };
    for (owner, raw) in rows {
        if !active.contains(&owner) {
            continue;
        }
        let profile: Profile =
            serde_json::from_value(app.vault.decode(&owner, "profile", &owner, &raw)?)
                .map_err(internal)?;
        profile.validate(app.local_mode)?;
        sqlx::query("INSERT INTO profiles(owner,state) VALUES(?,?)")
            .bind(owner)
            .bind(raw)
            .execute(&mut *db)
            .await
            .map_err(internal)?;
    }
    Ok(())
}
