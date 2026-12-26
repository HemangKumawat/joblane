use crate::{
    applications::{self as docs, bad, conflict},
    state::{ApiResult, App, now},
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Applied,
    Interview,
    Offer,
    Hired,
    Rejected,
    NoResponse,
    Withdrawn,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Applied {
    date: String,
    note: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    stage: Option<Stage>,
    note: Option<String>,
    // An empty string clears the date. Omission leaves it unchanged.
    deadline: Option<String>,
    followup_sent: Option<bool>,
    draft_id: Option<String>,
}

// No migration or receipt mutation: old submitted records acquire defaults on read.
// The initial applied event represents the person's existing explicit Send action.
pub fn record(value: &Value) -> Value {
    let mut tracking = value
        .get("tracking")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(
            || json!({"applied_at":null,"stage":"drafted","stages":[],"notes":[],"deadline":null}),
        );
    if tracking["drafts"].is_null() {
        tracking["drafts"] = json!([]);
    }
    if tracking["followup_sent"].is_null() {
        tracking["followup_sent"] = json!(0);
    }
    if tracking["applied_at"].is_null()
        && ["submitted", "submitted-unconfirmed"].contains(&value["status"].as_str().unwrap_or(""))
        && let Some(at) = value["attempted_at"].as_u64()
    {
        tracking["applied_at"] = json!(at);
        tracking["stage"] = json!("applied");
        tracking["stages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"at":at,"stage":"applied"}));
    }
    tracking
}
pub fn is_applied(value: &Value) -> bool {
    !value["tracking"]["applied_at"].is_null()
}
fn date_days(date: &str) -> ApiResult<u64> {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, c)| i != 4 && i != 7 && !c.is_ascii_digit())
    {
        return Err(bad(
            "Use a valid date in YYYY-MM-DD format (1970 or later).",
        ));
    }
    let year = date[..4].parse::<u64>().unwrap();
    let month = date[5..7].parse::<usize>().unwrap();
    let day = date[8..].parse::<u64>().unwrap();
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year < 1970 || !(1..=12).contains(&month) || day == 0 || day > months[month - 1] {
        return Err(bad(
            "Use a valid date in YYYY-MM-DD format (1970 or later).",
        ));
    }
    let before = |y: u64| 365 * y + y / 4 - y / 100 + y / 400;
    Ok(before(year - 1) - before(1969) + months[..month - 1].iter().sum::<u64>() + day - 1)
}
fn add_note(tracking: &mut Value, note: String, at: u64) -> ApiResult<()> {
    if note.trim().is_empty()
        || note.len() > 1000
        || note.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err(bad(
            "Notes need text, at most 1000 UTF-8 bytes, without control characters.",
        ));
    }
    let notes = tracking["notes"].as_array_mut().unwrap();
    if notes.len() >= 50 {
        return Err(bad("Application limit: fifty append-only notes."));
    }
    notes.push(json!({"at":at,"text":note}));
    Ok(())
}
fn add_stage(tracking: &mut Value, stage: Stage, at: u64) -> ApiResult<()> {
    let stages = tracking["stages"].as_array_mut().unwrap();
    if stages.len() >= 20 {
        return Err(bad("Application limit: twenty stage events."));
    }
    let stage = json!(stage);
    stages.push(json!({"at":at,"stage":stage}));
    tracking["stage"] = stage;
    Ok(())
}
pub async fn applied(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Applied>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    let mut value = docs::load(&app, &headers, &key).await?;
    if value["permission"]["allowed"] != false
        || !value["run"].is_null()
        || !value["attempted_at"].is_null()
        || is_applied(&value)
    {
        return Err(conflict(
            "Only an unsent manual application can be marked as applied yourself.",
        ));
    }
    let date = date_days(&input.date)?;
    // The person's local today may already be tomorrow in UTC (up to UTC+14).
    if date > now() / 86400 + 1 {
        return Err(bad("The applied date cannot be in the future."));
    }
    // The applied event and its note are dated when the person applied, not when they recorded it,
    // so quiet-day counts start from the real application date.
    let at = date * 86400;
    let mut tracking = record(&value);
    tracking["applied_at"] = json!(at);
    add_stage(&mut tracking, Stage::Applied, at)?;
    if let Some(note) = input.note {
        add_note(&mut tracking, note, at)?;
    }
    value["tracking"] = tracking;
    docs::save(&app, &value).await?;
    Ok(Json(docs::public(&app, &headers, value).await?))
}
pub async fn update(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Update>,
) -> ApiResult<Json<Value>> {
    let _guard = app.transition(&headers).await?;
    let mut value = docs::load(&app, &headers, &key).await?;
    let public = docs::public(&app, &headers, value.clone()).await?;
    let mut tracking = public["tracking"].clone();
    if input.stage.is_none()
        && input.note.is_none()
        && input.deadline.is_none()
        && input.followup_sent.is_none()
    {
        return Err(bad("Choose a stage, append a note or set a deadline."));
    }
    if input.followup_sent == Some(false)
        || (input.draft_id.is_some() && input.followup_sent != Some(true))
    {
        return Err(bad("Mark a follow-up as sent with followup_sent:true."));
    }
    if input.followup_sent == Some(true) {
        if !crate::application_drafts::followup_ready(&tracking, now()) {
            return Err(conflict(
                "Wait at least ten days after marking the previous follow-up as sent.",
            ));
        }
        let count = tracking["followup_sent"].as_u64().unwrap_or(0);
        if tracking["applied_at"].is_null() || count >= 2 {
            return Err(conflict(
                "At most two follow-ups can be marked as sent per application.",
            ));
        }
        let draft = tracking["drafts"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .rev()
            .find(|draft| {
                draft["kind"] == "followup"
                    && draft["sent_at"].is_null()
                    && input.draft_id.as_ref().is_none_or(|id| draft["id"] == *id)
            })
            .ok_or_else(|| conflict("No unsent follow-up draft found. Nothing was recorded."))?;
        draft["sent_at"] = json!(now());
        tracking["followup_sent"] = json!(count + 1);
    }
    if let Some(stage) = input.stage {
        if tracking["applied_at"].is_null() {
            return Err(conflict(
                "Apply yourself or send the owned test application before changing its stage.",
            ));
        }
        add_stage(&mut tracking, stage, now())?;
    }
    if let Some(note) = input.note {
        add_note(&mut tracking, note, now())?;
    }
    if let Some(deadline) = input.deadline {
        if !deadline.is_empty() {
            date_days(&deadline)?;
        }
        tracking["deadline"] = if deadline.is_empty() {
            Value::Null
        } else {
            json!(deadline)
        };
    }
    value["tracking"] = tracking;
    docs::save(&app, &value).await?;
    Ok(Json(docs::public(&app, &headers, value).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_and_append_only_limits() {
        assert_eq!(date_days("1970-01-01").unwrap(), 0);
        assert_eq!(
            date_days("2000-03-01").unwrap() - date_days("2000-02-28").unwrap(),
            2
        );
        for invalid in [
            "2026-02-29",
            "2100-02-29",
            "2026-04-31",
            "2026-00-01",
            "1969-01-01",
            "2026-1-01",
            "é2026-01-01",
        ] {
            assert!(date_days(invalid).is_err(), "{invalid}");
        }
        let mut tracking = record(&json!({}));
        for n in 0..50 {
            add_note(&mut tracking, n.to_string(), 0).unwrap();
        }
        assert!(add_note(&mut tracking, "overflow".into(), 0).is_err());
        assert_eq!(tracking["notes"][0]["text"], "0");
        assert!(add_note(&mut record(&json!({})), "ä".repeat(501), 0).is_err());
        for _ in 0..20 {
            add_stage(&mut tracking, Stage::Interview, 0).unwrap();
        }
        assert!(add_stage(&mut tracking, Stage::Offer, 0).is_err());
        assert_eq!(tracking["stages"].as_array().unwrap().len(), 20);
    }
}
