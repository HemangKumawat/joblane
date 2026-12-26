use crate::{
    state::{App, now},
    vault,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const MAX_AGE: u64 = 30 * 86400;
const MAX_BACKUP: usize = 200_000_000;

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
pub(crate) fn open_dir(path: &Path) -> std::io::Result<Dir> {
    if !path.is_absolute() {
        return Err(std::io::Error::other("Expected an absolute directory"));
    }
    let mut base = PathBuf::new();
    let mut components = path.components().peekable();
    while let Some(component) = components.peek() {
        if matches!(
            component,
            std::path::Component::Prefix(_) | std::path::Component::RootDir
        ) {
            base.push(components.next().unwrap());
        } else {
            break;
        }
    }
    let mut dir = Dir::open_ambient_dir(base, cap_std::ambient_authority())?;
    for component in components {
        match component {
            std::path::Component::Normal(name) => dir = dir.open_dir_nofollow(name)?,
            _ => return Err(std::io::Error::other("Unsafe directory component")),
        }
    }
    Ok(dir)
}
pub fn collect_files(dir: &Path) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let root = match open_dir(dir) {
        Ok(root) => root,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e.into()),
    };
    // Names always use '/', so exports and backups are identical on every platform.
    let mut pending = vec![(String::new(), root)];
    let mut total = 0;
    let mut path_bytes = 0;
    let mut entries = 0;
    while let Some((prefix, directory)) = pending.pop() {
        // Capability-relative handles pin every directory on all supported platforms.
        for entry in directory.entries()? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if !kind.is_file() && !kind.is_dir() {
                continue;
            }
            let file_name = entry.file_name();
            let file_name = file_name.to_str().ok_or("Non-UTF8 file path")?;
            let name = if prefix.is_empty() {
                file_name.to_owned()
            } else {
                format!("{prefix}/{file_name}")
            };
            // CLI installs and caches are reinstalled on first use; they would exceed the caps.
            if kind.is_dir()
                && [".npm", ".cache", ".local/share/claude"]
                    .iter()
                    .any(|v| name == *v || name.ends_with(&format!("/{v}")))
            {
                continue;
            }
            path_bytes += name.len();
            if name.len() > 1024 || name.split('/').count() > 16 || path_bytes > 1_000_000 {
                return Err("Backup/export pathname budget exceeded (16 levels, 1024 bytes per path, 1 MB total)".into());
            }
            entries += 1;
            if entries > 5000 {
                return Err("Backup/export exceeds 5000 entries".into());
            }
            if name == "master.key" || name.ends_with(".sock") {
                continue;
            }
            if kind.is_dir() {
                match directory.open_dir_nofollow(entry.file_name()) {
                    Ok(dir) => pending.push((name, dir)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                continue;
            }
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NONBLOCK);
            }
            let file = match entry.open_with(&options) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let meta = file.metadata()?;
            if !meta.is_file() {
                continue;
            }
            if meta.len() > 100_000_000 - total {
                return Err("Backup/export exceeds 100 MB or 5000 files".into());
            }
            let mut bytes = Vec::new();
            file.take(100_000_001 - total).read_to_end(&mut bytes)?;
            total += bytes.len() as u64;
            if total > 100_000_000 {
                return Err("Backup/export exceeds 100 MB".into());
            }
            files.insert(name, STANDARD.encode(bytes));
        }
    }
    Ok(files)
}
fn unpack(dir: &Path, files: &BTreeMap<String, String>) -> Result<()> {
    // No files means no worker ever existed: an empty directory would make
    // export try to start a test-only worker for them.
    if files.is_empty() {
        return Ok(());
    }
    vault::private_dir(dir)?;
    for (name, raw) in files {
        let path = Path::new(name);
        if path.as_os_str().is_empty()
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || name == "master.key"
        {
            return Err("Unsafe backup path".into());
        }
        let target = dir.join(path);
        vault::private_dir(target.parent().ok_or("Missing parent")?)?;
        vault::write_private_new(&target, &STANDARD.decode(raw)?)?;
    }
    Ok(())
}
fn backup_dir(app: &App) -> Result<PathBuf> {
    let path = std::env::var_os("JOBLANE_BACKUP_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            crate::runtime::home()
                .join(".local/share/joblane-backups")
                .join(crate::applications::hash(
                    app.data_dir.as_os_str().as_encoded_bytes(),
                ))
        });
    if !path.is_absolute()
        || path.starts_with(&app.root)
        || path.starts_with(&app.secrets_dir)
        || app.secrets_dir.starts_with(&path)
        || path.starts_with(&app.data_dir)
    {
        return Err("Backups must be separate from state, repository and encryption keys".into());
    }
    vault::private_dir(&path)?;
    Ok(path)
}
pub fn prune(app: &App) -> Result<usize> {
    let mut count = 0;
    for entry in std::fs::read_dir(backup_dir(app)?)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(epoch) = name
            .strip_prefix("joblane-")
            .and_then(|s| s.strip_suffix(".enc"))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if now().saturating_sub(epoch) > MAX_AGE && entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
            count += 1;
        }
    }
    Ok(count)
}
pub async fn save(app: &App) -> Result<PathBuf> {
    prune(app)?;
    // The instance lock ensures the gateway and all its workers are stopped before snapshotting.
    let mut snapshot = json!({"version":1,"created_at":now(),"accounts":[],"applications":[],"saved_jobs":[],"runs":[],"files":{},"workers":{}});
    let accounts: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT name,password,created FROM accounts")
            .fetch_all(&app.db)
            .await?;
    for (name, password, created) in accounts {
        snapshot["accounts"]
            .as_array_mut()
            .unwrap()
            .push(json!([name, password, created]));
        snapshot["workers"][&name] =
            json!(collect_files(&crate::test_worker::data_path(app, &name))?);
    }
    for table in ["applications", "runs", "saved_jobs"] {
        let rows: Vec<(String, String, String)> = sqlx::query_as(if table == "applications" {
            "SELECT id,owner,state FROM applications"
        } else if table == "saved_jobs" {
            "SELECT id,owner,state FROM saved_jobs"
        } else {
            "SELECT id,owner,state FROM runs"
        })
        .fetch_all(&app.db)
        .await?;
        snapshot[table] = json!(rows);
    }
    snapshot["profiles"] = json!(crate::profile::rows(app).await.map_err(|e| e.1)?);
    for entry in std::fs::read_dir(&app.data_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type()?.is_file()
            && name.ends_with(".png")
            && uuid::Uuid::parse_str(name.trim_end_matches(".png")).is_ok()
        {
            snapshot["files"][name] = json!(STANDARD.encode(std::fs::read(entry.path())?));
        }
    }
    let key = vault::key(&app.secrets_dir.join("backup.key"))?;
    let bytes =
        vault::seal(&key, "joblane-backup-v1", &serde_json::to_vec(&snapshot)?).map_err(|e| e.1)?;
    // A backup restore() would refuse is no backup; fail while the data is still here.
    if bytes.len() > MAX_BACKUP {
        return Err(
            "Backup exceeds the restore size limit. Delete applications or runs first.".into(),
        );
    }
    let path = backup_dir(app)?.join(format!("joblane-{}.enc", now()));
    if path.try_exists()? {
        return Err("A backup was already written this second. Retry.".into());
    }
    // Publish only synced bytes: an interrupted write must not leave a torn file under a
    // restorable name, where it passes as a backup until the day restore needs it.
    vault::write_private_replace(&path, &bytes)?;
    Ok(path)
}
pub async fn restore(app: &App, path: &Path) -> Result<()> {
    let key_path = app.secrets_dir.join("backup.key");
    if !key_path.is_file() {
        return Err(
            "Restore needs the original separately retained backup key and deletion journal".into(),
        );
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() > MAX_BACKUP {
        return Err("Backup exceeds size limit".into());
    }
    let key = vault::key(&key_path)?;
    let snapshot: Value =
        serde_json::from_slice(&vault::open(&key, "joblane-backup-v1", &bytes).map_err(|e| e.1)?)?;
    let created = snapshot["created_at"]
        .as_u64()
        .ok_or("Missing backup time")?;
    if snapshot["version"] != 1 || created > now() || now() - created > MAX_AGE {
        return Err("Unsupported or expired backup; maximum age is 30 days".into());
    }
    let existing: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM applications)+(SELECT count(*) FROM runs)+(SELECT count(*) FROM accounts)+(SELECT count(*) FROM profiles)+(SELECT count(*) FROM saved_jobs)",
    )
    .fetch_one(&app.db)
    .await?;
    if existing != 0 {
        return Err(
            "Restore only into a fresh empty state directory; existing data is never overwritten"
                .into(),
        );
    }
    let deleted = crate::privacy::deletions(app).map_err(|e| e.1)?;
    let accounts: Vec<(String, String, i64)> =
        serde_json::from_value(snapshot["accounts"].clone())?;
    // An empty database does not prove a fresh worker destination. Reject retained trees before
    // writing any restored files, including symlinks planted through a previous worker's /data.
    for (name, _, _) in &accounts {
        if !crate::runtime::valid_user(name) {
            return Err("Invalid backup account".into());
        }
        if app.local_mode != (name == "local") {
            return Err("Restore a backup in the local/multi mode it was made in".into());
        }
        match std::fs::symlink_metadata(crate::test_worker::data_path(app, name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => {
                return Err(
                    "Restore requires fresh worker directories; retained paths are refused".into(),
                );
            }
        }
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM accounts")
        .execute(&mut *tx)
        .await?;
    let mut active = vec![];
    for (name, password, created) in accounts {
        if deleted.contains(&name) {
            continue;
        }
        if !crate::runtime::valid_user(&name)
            || !app.vault.dir.join(format!("{name}.key")).is_file()
        {
            return Err("Missing original account key or invalid account".into());
        }
        sqlx::query("INSERT INTO accounts VALUES(?,?,?)")
            .bind(&name)
            .bind(password)
            .bind(created)
            .execute(&mut *tx)
            .await?;
        active.push(name);
    }
    let mut run_ids = vec![];
    for table in ["applications", "runs", "saved_jobs"] {
        let rows: Vec<(String, String, String)> =
            serde_json::from_value(if table == "saved_jobs" && snapshot.get(table).is_none() {
                json!([])
            } else {
                snapshot[table].clone()
            })?;
        for (id, owner, state) in rows {
            if !active.contains(&owner) {
                continue;
            }
            if uuid::Uuid::parse_str(&id).is_err() {
                return Err("Invalid backup resource id".into());
            }
            app.vault
                .decode(
                    &owner,
                    if table == "runs" {
                        "run"
                    } else if table == "saved_jobs" {
                        "saved_job"
                    } else {
                        "application"
                    },
                    &id,
                    &state,
                )
                .map_err(|e| e.1)?;
            sqlx::query(if table == "applications" {
                "INSERT INTO applications VALUES(?,?,?)"
            } else if table == "saved_jobs" {
                "INSERT INTO saved_jobs VALUES(?,?,?)"
            } else {
                "INSERT INTO runs VALUES(?,?,?)"
            })
            .bind(&id)
            .bind(&owner)
            .bind(state)
            .execute(&mut *tx)
            .await?;
            if table == "runs" {
                run_ids.push(id);
            }
        }
    }
    crate::profile::restore(app, &mut tx, &active, snapshot.get("profiles"))
        .await
        .map_err(|e| e.1)?;
    // Restored files land outside the transaction. A failed restore must leave the destination
    // as fresh as it found it; otherwise every retry is refused as retained state.
    let mut created: Vec<PathBuf> = Vec::new();
    let written = async {
        let files: BTreeMap<String, String> = serde_json::from_value(snapshot["files"].clone())?;
        for (name, raw) in files {
            if !name.ends_with(".png")
                || !run_ids.contains(&name.trim_end_matches(".png").to_owned())
            {
                continue;
            }
            let bytes = STANDARD.decode(raw)?;
            let path = app.data_dir.join(name);
            vault::write_private_new(&path, &bytes)?;
            created.push(path);
        }
        for user in &active {
            let files: BTreeMap<String, String> =
                serde_json::from_value(snapshot["workers"][user].clone())?;
            let dir = crate::test_worker::data_path(app, user);
            // Checked absent above, so everything under it comes from this restore.
            created.push(dir.clone());
            unpack(&dir, &files)?;
        }
        sqlx::query("INSERT OR REPLACE INTO settings VALUES('accounts-initialized','1')")
            .execute(&mut *tx)
            .await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    let committed: Result<()> = match written {
        Ok(()) => tx.commit().await.map_err(Into::into),
        Err(error) => Err(error),
    };
    if let Err(error) = committed {
        for path in created.iter().rev() {
            let removed = match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
                Ok(_) => std::fs::remove_file(path),
                Err(e) => Err(e),
            };
            if let Err(e) = removed
                && e.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("Restore cleanup failed for {}: {e}", path.display());
            }
        }
        return Err(error);
    }
    crate::privacy::replay(app).await.map_err(|e| e.1)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn export_pins_directories_and_never_follows_worker_symlinks() {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("joblane-export-race-{}", crate::state::id()));
        let home = base.join("home");
        let outside = base.join("operator");
        std::fs::create_dir_all(home.join("dir")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(home.join("dir/safe"), b"synthetic user file").unwrap();
        std::fs::write(outside.join("private"), b"synthetic operator sentinel").unwrap();
        std::os::unix::fs::symlink(&outside, home.join("link")).unwrap();
        assert!(collect_files(&home.join("link")).is_err());
        assert!(!collect_files(&home).unwrap().contains_key("link/private"));
        let moving = home.clone();
        let writer = std::thread::spawn(move || {
            for _ in 0..400 {
                std::fs::rename(moving.join("dir"), moving.join("parked")).unwrap();
                std::os::unix::fs::symlink(&outside, moving.join("dir")).unwrap();
                std::fs::remove_file(moving.join("dir")).unwrap();
                std::fs::rename(moving.join("parked"), moving.join("dir")).unwrap();
            }
        });
        for _ in 0..200 {
            if let Ok(files) = collect_files(&home) {
                for raw in files.values() {
                    assert_ne!(
                        STANDARD.decode(raw).unwrap(),
                        b"synthetic operator sentinel"
                    );
                }
            }
        }
        writer.join().unwrap();
        std::fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn export_skips_installed_cli_programs_and_caches_but_keeps_logins() {
        // Backups walk the worker folder (home/...), exports the home itself: both must skip.
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("joblane-cli-{}", crate::state::id()));
        let home = base.join("home");
        for dir in [
            ".npm/lib",
            ".cache/x",
            ".local/share/claude/versions",
            ".codex",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join(".npm/lib/big"), b"vendor").unwrap();
        std::fs::write(home.join(".local/share/claude/versions/1"), b"vendor").unwrap();
        std::fs::write(home.join(".codex/auth.json"), b"synthetic login").unwrap();
        let export = collect_files(&home).unwrap();
        let backup = collect_files(&base).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(export.keys().collect::<Vec<_>>(), [".codex/auth.json"]);
        assert_eq!(backup.keys().collect::<Vec<_>>(), ["home/.codex/auth.json"]);
    }
    #[test]
    fn restore_creates_no_worker_folder_for_an_account_without_worker_files() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("joblane-unpack-{}", crate::state::id()))
            .join("user_a");
        unpack(&dir, &BTreeMap::new()).unwrap();
        assert!(!dir.parent().unwrap().exists());
    }
    #[test]
    fn export_bounds_path_depth_and_cumulative_names_even_for_empty_files() {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("joblane-export-budget-{}", crate::state::id()));
        let deep = (0..17).fold(base.clone(), |path, _| path.join("part"));
        std::fs::create_dir_all(&deep).unwrap();
        assert!(
            collect_files(&base)
                .unwrap_err()
                .to_string()
                .contains("pathname budget")
        );
        std::fs::remove_dir_all(&base).unwrap();
        // Absolute paths stay below macOS's 1024-byte limit; 1400 x 753-byte names exceed 1 MB.
        let wide = (0..3).fold(base.clone(), |path, _| path.join("d".repeat(200)));
        std::fs::create_dir_all(&wide).unwrap();
        for index in 0..1400 {
            std::fs::write(wide.join(format!("{index:0150}")), b"").unwrap();
        }
        assert!(
            collect_files(&base)
                .unwrap_err()
                .to_string()
                .contains("pathname budget")
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}
