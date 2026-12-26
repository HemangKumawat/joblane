use crate::state::{ApiResult, App, internal, now};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io::Write, sync::Arc};

pub fn deletions(app: &App) -> ApiResult<Vec<String>> {
    let path = app.secrets_dir.join("deletions.jsonl");
    let raw = match std::fs::read_to_string(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(internal(e)),
    };
    raw.lines()
        .map(|line| {
            let value: Value = serde_json::from_str(line).map_err(internal)?;
            value["owner"]
                .as_str()
                .filter(|v| crate::runtime::valid_user(v))
                .map(str::to_owned)
                .ok_or_else(|| internal("Invalid deletion journal"))
        })
        .collect()
}
pub async fn purge(app: &App, user: &str) -> ApiResult<()> {
    // Shred encrypted records first. Plaintext terminal context still requires home removal below.
    app.vault.destroy(user)?;
    let worker_key = app.secrets_dir.join(format!("worker-{user}.key"));
    match std::fs::remove_file(worker_key) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(internal(e)),
    }
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM runs WHERE owner=?")
        .bind(user)
        .fetch_all(&app.db)
        .await
        .map_err(internal)?;
    for id in &ids {
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(internal("Invalid stored run id"));
        }
        let job = app.jobs.lock().await.remove(id);
        if let Some(job) = job {
            job.worker.stop().await;
        }
        match tokio::fs::remove_file(app.data_dir.join(format!("{id}.png"))).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(internal(e)),
        }
    }
    let mut tx = app.db.begin().await.map_err(internal)?;
    for table in ["applications", "runs", "profiles", "saved_jobs"] {
        sqlx::query(match table {
            "applications" => "DELETE FROM applications WHERE owner=?",
            "profiles" => "DELETE FROM profiles WHERE owner=?",
            "saved_jobs" => "DELETE FROM saved_jobs WHERE owner=?",
            _ => "DELETE FROM runs WHERE owner=?",
        })
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    sqlx::query("DELETE FROM accounts WHERE name=?")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let data = crate::test_worker::data_path(app, user);
    // The sandboxed user owns these files and may chmod a directory read-only. The worker is
    // stopped by now; restore u+rwx on real directories (never through a symlink) so removal
    // cannot fail and block every later start's deletion replay.
    let mut dirs = vec![data.clone()];
    while let Some(dir) = dirs.pop() {
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(internal(e)),
        }
        crate::vault::private_dir(&dir).map_err(internal)?;
        for entry in std::fs::read_dir(&dir).map_err(internal)? {
            let entry = entry.map_err(internal)?;
            if entry.file_type().map_err(internal)?.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    match tokio::fs::remove_dir_all(data).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(internal(e)),
    }
    // Erase the delivered first-login credential too; never retain a deleted user's token.
    let _files = app.account_files.lock().await;
    let path = app.secrets_dir.join("invites.txt");
    if path.exists() {
        let mut invites: Value =
            serde_json::from_slice(&std::fs::read(&path).map_err(internal)?).map_err(internal)?;
        invites
            .as_object_mut()
            .ok_or_else(|| internal("Invalid invite file"))?
            .remove(user);
        crate::vault::write_private_replace(
            &path,
            &serde_json::to_vec_pretty(&invites).map_err(internal)?,
        )
        .map_err(internal)?;
    }
    Ok(())
}
pub async fn replay(app: &App) -> ApiResult<()> {
    for user in deletions(app)? {
        purge(app, &user).await?;
    }
    Ok(())
}
pub async fn delete(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<StatusCode> {
    let _guard = app.transition(&headers).await?;
    let user = app.auth(&headers).await?;
    // Journal lives beside the separate keys, outside snapshots. Sync it before any deletion.
    {
        let _files = app.account_files.lock().await;
        let mut journal = crate::vault::private_options()
            .append(true)
            .create(true)
            .open(app.secrets_dir.join("deletions.jsonl"))
            .map_err(internal)?;
        let line = format!("{}\n", json!({"owner":user,"at":now()}));
        journal.write_all(line.as_bytes()).map_err(internal)?;
        journal.sync_all().map_err(internal)?;
    }
    app.revoke(&user).await?;
    purge(&app, &user).await?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn export(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Response> {
    let _guard = app.transition(&headers).await?;
    let user = app.auth(&headers).await?;
    let mut result = json!({"account":user,"exported_at":now(),"applications":[],"saved_jobs":[],"runs":[],"confirmation_files":{},"keys":[],"note":"Saved jobs include job links, descriptions and manually chosen status. Documents include the uploaded PDF bytes in base64. API keys are represented by provider/model/last four characters; secret values and live terminal replay are never exported by the control service. No terminal replay is saved. Export closes your test terminal to snapshot its files. Synthetic worker home files are included below; symlinks and device files are excluded."});
    result["profile"] =
        serde_json::to_value(crate::profile::load(&app, &user).await?).map_err(internal)?;
    for (table, kind) in [
        ("applications", "application"),
        ("runs", "run"),
        ("saved_jobs", "saved_job"),
    ] {
        let rows: Vec<(String, String)> = sqlx::query_as(if table == "applications" {
            "SELECT id,state FROM applications WHERE owner=?"
        } else if table == "saved_jobs" {
            "SELECT id,state FROM saved_jobs WHERE owner=?"
        } else {
            "SELECT id,state FROM runs WHERE owner=?"
        })
        .bind(&user)
        .fetch_all(&app.db)
        .await
        .map_err(internal)?;
        for (id, raw) in rows {
            result[table]
                .as_array_mut()
                .unwrap()
                .push(app.vault.decode(&user, kind, &id, &raw)?);
            if table == "runs" {
                let path = app.data_dir.join(format!("{id}.png"));
                if path.exists() {
                    let bytes = app.vault.decrypt_file(
                        &user,
                        &id,
                        &std::fs::read(path).map_err(internal)?,
                    )?;
                    result["confirmation_files"][id] = json!(STANDARD.encode(bytes));
                }
            }
        }
    }
    let data = crate::test_worker::data_path(&app, &user);
    if data.is_dir() {
        // Ask the isolated worker for metadata; never open a user-controlled SQLite path on the host.
        let worker = crate::terminal::worker(&app, &headers).await?;
        let response = worker
            .client
            .get(worker.url("/keys"))
            .send()
            .await
            .map_err(internal)?;
        if !response.status().is_success() {
            return Err(internal("Worker export failed"));
        }
        let keys: Value = response.json().await.map_err(internal)?;
        result["keys"] = keys["keys"].clone();
        // Freeze user-controlled file mutation before walking the home, under this owner's lock.
        worker.stop().await;
        app.terminals.lock().await.remove(&user);
    }
    result["worker_home_files"] = json!(
        crate::backup::collect_files(&crate::test_worker::data_path(&app, &user).join("home"))
            .map_err(internal)?
    );
    Ok((
        [
            ("content-type", "application/json"),
            (
                "content-disposition",
                "attachment; filename=joblane-account-export.json",
            ),
        ],
        serde_json::to_vec_pretty(&result).map_err(internal)?,
    )
        .into_response())
}
pub async fn notice(State(app): State<Arc<App>>) -> Json<Value> {
    if app.local_mode {
        return Json(json!({
            "mode":"Local workspace on your own device. No Joblane account or hosted service is used.",
            "stored":"Your saved profile (confirmed facts, contact details, language levels and work-permit answers), saved jobs (links, descriptions and manual status), CVs, documents, reports, receipts and application tracking notes, dates, message drafts and follow-ups marked sent live in your local state folder. API-key ciphertext and CLI sign-in files live in its workers/local folder. Encryption keys are stored separately in your configured secrets folder, outside backups. Prepare in terminal creates plaintext cover, answers, facts and filtered interview context in the saved terminal home; proposed facts there are plaintext too. Destroying encryption keys alone does not erase these files. Application deletion removes its live context folder; account deletion removes the terminal home. Existing exports and backups may retain copies until removed or expired. Protect both locations and keep exports private.",
            "terminal":"The terminal runs as your OS user and can read or change files on your computer. Its saved home is inside Joblane data. It has normal network access. Use tools and commands you trust. Chromium keeps its own browser sandbox enabled. Open the private launch URL printed on startup. Its 0600 installation token exchanges for a browser cookie; private API and terminal requests also require a proof held in origin-scoped browser storage, so a cookie exposed on another port is insufficient. Programs running as your OS user can read that token and your files; protect your OS account.",
            "recipients":"No central Joblane service receives your data. GitHub receives your IP and app version when you click Check for updates. This local-only check never downloads or runs an installer. Optional Find jobs sends your search words to freehire.me, a third party under its own terms; it is off by default and local-mode only. Joblane does not save searches. Results are saved only when you click Save job; saved jobs stay on this device until you delete them. Optional AI sends supplied text to the provider you connect, under your own account and billing. CLI tools use their own normal vendor login and terms. Application automation currently uses owned synthetic forms; real sites stay manual. Vendor CAPTCHA demos contact their official test services.",
            "controls":"Export and delete your profile, saved jobs and saved documents in this app. Export excludes API secret values and installed CLI programs/caches, but terminal home files may contain CLI credentials: keep the export private. Use each CLI's logout and the provider's console to revoke credentials. Terminal history and challenge frames are not archived.",
            "phones":"Optional phone access is off after startup. Each paired phone can use the same documents and shell. Pairing stores an encrypted name/expiry and session-token/proof digests for up to 30 days; QR secrets and raw session tokens are not saved. Revoke phones in laptop Settings. Phone pairings are excluded from backups and exports. The installed web app caches no private data.",
            "retention":"Saved documents remain until deletion. Temporary browser profiles are removed when a run closes; abandoned browsers expire after ten minutes. There is no scheduled backup or remote telemetry. Stopping preserves saved data. Delete saved data through Privacy; remove the local state and secrets folders only after stopping if you want to remove this installation."
        }));
    }
    Json(
        json!({"mode":"Synthetic development preview only; worker-VM and operator/legal release checks remain open.","operator":"Your configured remote operator. Contact the person who supplied your invitation for access, correction, deletion or an incident. A verified legal identity/address/contact must be provided before personal-data use.","purpose_and_basis":"Invite-only application preparation at your request; necessary account security. This preview accepts invented data only. The controller must document the actual contract/legal basis before real CVs are accepted.","stored":"Account name and salted password hash, expiring sessions, saved profiles (confirmed facts, contacts, CEFR language levels and work-permit answers), CV PDFs, job details, saved jobs (if restored from a backup; saving jobs is local-mode only), prepared documents, receipts and application tracking notes, dates, message drafts and follow-ups marked sent. Optional synthetic API-key ciphertext lives in your separate test worker directory; its key is outside backups. Prepared terminal context and proposed facts are plaintext in the saved worker home. Application deletion removes its live context folder; account deletion removes its home. Destroying encryption keys alone does not erase plaintext copies, which can remain in existing exports/backups until removed or expired. Terminal history/replay and CAPTCHA frames/one-time codes are not archived.","recipients":"This server's operator and hosting provider. No analytics, advertising, public registration, email or payments. Current mock AI makes no external request. Live AI providers, DPAs, subprocessors and international-transfer safeguards require verification before release. An employer gets its own copy if a real application is sent in a future release.","retention":"Saved profiles, CVs/documents and receipts stay until you delete them. Temporary browser profiles and challenge state are cleared at close; abandoned jobs expire within 24 hours. Security rate-limit records expire after 7 days. Account deletion immediately revokes sessions and removes live files and encryption keys. Encrypted backups expire after 30 days and every restore replays the separate deletion journal. No scheduled backups are enabled.","rights":"Export your profile, saved jobs, documents, receipts and worker home files, change your password, revoke all sessions, or delete your account in Privacy. Contact the operator for correction, restriction, objection and other rights; rights requests must be handled within the applicable deadline. You may complain to the competent data-protection authority.","release_limits":"Use synthetic data only. This preview is not the final private trial: per-person VMs, protected worker networking, trusted HTTPS entry point and the operator's legal/privacy arrangements are outside this local release."}),
    )
}
