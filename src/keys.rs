// Runs in the worker, never in the shared gateway. Each worker has its own database/key.
use crate::state::{ApiResult, internal};
use axum::http::StatusCode;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::{
    io::{Read, Write},
    path::Path,
};
use tokio::sync::Mutex;

pub const PROVIDERS: [&str; 4] = ["anthropic", "openai", "openrouter", "google"];
pub struct Keys {
    pub db: SqlitePool,
    master: aead::LessSafeKey,
    // Serializes delete/replace with app calls: after deletion returns no in-flight call can use it.
    pub operation: Mutex<()>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyInput {
    pub key: String,
    pub model: String,
    #[serde(default)]
    pub paid_service_confirmed: bool,
}
#[derive(Serialize)]
pub struct Masked {
    pub provider: String,
    pub last4: String,
    pub model: String,
}
pub fn validate(provider: &str, input: &KeyInput) -> ApiResult<()> {
    if !PROVIDERS.contains(&provider)
        || !(12..=512).contains(&input.key.len())
        || !input.key.bytes().all(|c| c.is_ascii_graphic())
        || input.model.is_empty()
        || input.model.len() > 120
        || input
            .model
            .split('/')
            .any(|part| ["", ".", ".."].contains(&part))
        || (provider == "google" && input.model.contains('/'))
        || !input
            .model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Choose a supported provider, model and valid key.",
        ));
    }
    if provider == "google" && !input.paid_service_confirmed {
        return Err((
            StatusCode::BAD_REQUEST,
            "Google API in Europe requires eligible paid-service billing confirmation.",
        ));
    }
    Ok(())
}
impl Keys {
    pub async fn open(dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let path = std::env::var_os("JOBLANE_WORKER_KEY_FILE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| dir.join("master.key"));
        let mut bytes = [0u8; 32];
        if std::fs::symlink_metadata(&path).is_err() {
            // Write a temporary file, then link it into place: an interrupted write never
            // leaves a short master.key that would lock this user's worker out for good.
            let tmp = dir.join("master.key.tmp");
            if let Err(e) = std::fs::remove_file(&tmp)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
            SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| "Key generation failed")?;
            let mut file = crate::vault::private_options()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            let linked = std::fs::hard_link(&tmp, &path);
            std::fs::remove_file(&tmp)?;
            if let Err(e) = linked
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        let meta = std::fs::symlink_metadata(&path)?;
        if !meta.is_file() || !crate::vault::private_mode(&path) || meta.len() != 32 {
            return Err("Worker master key must be a regular 0600 file of 32 bytes".into());
        }
        std::fs::File::open(&path)?.read_exact(&mut bytes)?;
        let master = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| "Invalid master key")?,
        );
        bytes.fill(0);
        let db = SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(dir.join("keys.sqlite"))
                .pragma("secure_delete", "ON")
                .create_if_missing(true),
        )
        .await?;
        sqlx::query("PRAGMA secure_delete=ON").execute(&db).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS credentials(provider TEXT PRIMARY KEY, ciphertext BLOB NOT NULL, last4 TEXT NOT NULL, model TEXT NOT NULL)").execute(&db).await?;
        #[cfg(unix)]
        std::fs::set_permissions(dir.join("keys.sqlite"), {
            use std::os::unix::fs::PermissionsExt;
            std::fs::Permissions::from_mode(0o600)
        })?;
        Ok(Self {
            db,
            master,
            operation: Mutex::new(()),
        })
    }
    fn seal(&self, provider: &str, plaintext: &[u8]) -> ApiResult<Vec<u8>> {
        let mut nonce = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| internal("Encryption nonce failed"))?;
        let mut ciphertext = plaintext.to_vec();
        self.master
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(provider),
                &mut ciphertext,
            )
            .map_err(|_| internal("Encryption failed"))?;
        let mut result = nonce.to_vec();
        result.extend(ciphertext);
        Ok(result)
    }
    fn open_secret(&self, provider: &str, ciphertext: &[u8]) -> ApiResult<String> {
        if ciphertext.len() < 28 {
            return Err(internal("Invalid encrypted credential"));
        }
        let nonce: [u8; 12] = ciphertext[..12].try_into().unwrap();
        let mut content = ciphertext[12..].to_vec();
        let plain = self
            .master
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(provider),
                &mut content,
            )
            .map_err(|_| internal("Credential authentication failed"))?;
        String::from_utf8(plain.to_vec()).map_err(|_| internal("Invalid credential encoding"))
    }
    pub async fn put(&self, provider: &str, input: KeyInput) -> ApiResult<()> {
        validate(provider, &input)?;
        let ciphertext = self.seal(provider, input.key.as_bytes())?;
        let last4 = &input.key[input.key.len() - 4..];
        sqlx::query("INSERT INTO credentials VALUES(?,?,?,?) ON CONFLICT(provider) DO UPDATE SET ciphertext=excluded.ciphertext,last4=excluded.last4,model=excluded.model")
            .bind(provider).bind(ciphertext).bind(last4).bind(input.model).execute(&self.db).await.map_err(|_| internal("Credential write failed"))?;
        Ok(())
    }
    pub async fn list(&self) -> ApiResult<Vec<Masked>> {
        let rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT provider,last4,model FROM credentials ORDER BY provider")
                .fetch_all(&self.db)
                .await
                .map_err(|_| internal("Credential list failed"))?;
        Ok(rows
            .into_iter()
            .map(|(provider, last4, model)| Masked {
                provider,
                last4,
                model,
            })
            .collect())
    }
    pub async fn get(&self, provider: &str) -> ApiResult<(String, String)> {
        let row: Option<(Vec<u8>, String)> =
            sqlx::query_as("SELECT ciphertext,model FROM credentials WHERE provider=?")
                .bind(provider)
                .fetch_optional(&self.db)
                .await
                .map_err(|_| internal("Credential read failed"))?;
        let (ciphertext, model) = row.ok_or((
            StatusCode::CONFLICT,
            "No key connected. Add your own API key in Settings.",
        ))?;
        Ok((self.open_secret(provider, &ciphertext)?, model))
    }
    pub async fn delete(&self, provider: &str) -> ApiResult<()> {
        sqlx::query("DELETE FROM credentials WHERE provider=?")
            .bind(provider)
            .execute(&self.db)
            .await
            .map_err(|_| internal("Credential deletion failed"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn encryption_rejects_tampering_and_survives_restart() {
        let dir = std::env::temp_dir().join(format!("joblane-keys-{}", crate::state::id()));
        std::fs::create_dir(&dir).unwrap();
        // A write interrupted before the link leaves only a temporary file behind.
        std::fs::write(dir.join("master.key.tmp"), b"short").unwrap();
        let keys = Keys::open(&dir).await.unwrap();
        assert!(!dir.join("master.key.tmp").exists());
        assert_eq!(std::fs::metadata(dir.join("master.key")).unwrap().len(), 32);
        let encrypted = keys.seal("openai", b"synthetic-key-abc123").unwrap();
        assert!(!encrypted.windows(13).any(|v| v == b"synthetic-key"));
        assert!(keys.open_secret("google", &encrypted).is_err());
        let mut tampered = encrypted.clone();
        tampered[15] ^= 1;
        assert!(keys.open_secret("openai", &tampered).is_err());
        // Windows cannot delete a database file that a pooled connection still holds open.
        keys.db.close().await;
        drop(keys);
        let reopened = Keys::open(&dir).await.unwrap();
        assert_eq!(
            reopened.open_secret("openai", &encrypted).unwrap(),
            "synthetic-key-abc123"
        );
        reopened.db.close().await;
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
