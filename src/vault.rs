use crate::state::{ApiResult, internal};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
pub fn private_options() -> crate::vault_windows::Options {
    crate::vault_windows::Options::default()
}
#[cfg(unix)]
pub fn private_options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    options
}
pub fn private_mode(path: &Path) -> bool {
    #[cfg(unix)]
    {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o777 == 0o600)
    }
    #[cfg(windows)]
    {
        crate::vault_windows::private_mode(path)
    }
}

pub fn private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    return crate::vault_windows::private_dir(path);
    #[cfg(unix)]
    {
        std::fs::create_dir_all(path)?;
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_dir() {
            return Err(std::io::Error::other("Expected a private directory"));
        }
        #[cfg(unix)]
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
}
pub fn write_private_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = private_options().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}
/// Replace a file atomically: a crash leaves either the old or the new bytes, never a torn file.
pub fn write_private_replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        crate::state::id()
    ));
    write_private_new(&temp, bytes)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}
pub fn key(path: &Path) -> Result<[u8; 32], Box<dyn std::error::Error>> {
    if !path.try_exists()? {
        let mut bytes = [0; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "Key generation failed")?;
        write_private_new(path, &bytes)?;
    }
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() != 32 || !private_mode(path) {
        return Err("Encryption key must be a regular 0600 file of 32 bytes".into());
    }
    let mut bytes = [0; 32];
    private_options()
        .read(true)
        .open(path)?
        .read_exact(&mut bytes)?;
    Ok(bytes)
}
pub fn seal(key: &[u8; 32], aad: &str, plain: &[u8]) -> ApiResult<Vec<u8>> {
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| internal("Invalid key"))?,
    );
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| internal("Nonce failed"))?;
    let mut bytes = plain.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(aad),
        &mut bytes,
    )
    .map_err(|_| internal("Encryption failed"))?;
    Ok([nonce.to_vec(), bytes].concat())
}
pub fn open(key: &[u8; 32], aad: &str, bytes: &[u8]) -> ApiResult<Vec<u8>> {
    if bytes.len() < 28 {
        return Err(internal("Truncated encrypted data"));
    }
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| internal("Invalid key"))?,
    );
    let nonce = bytes[..12].try_into().unwrap();
    let mut data = bytes[12..].to_vec();
    let plain = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad),
            &mut data,
        )
        .map_err(|_| internal("Encrypted data authentication failed"))?;
    Ok(plain.to_vec())
}
pub struct Vault {
    pub dir: PathBuf,
}
impl Vault {
    fn path(&self, owner: &str) -> ApiResult<PathBuf> {
        if !crate::runtime::valid_user(owner) {
            return Err(internal("Invalid account identity"));
        }
        Ok(self.dir.join(format!("{owner}.key")))
    }
    pub fn ensure(&self, owner: &str) -> ApiResult<()> {
        key(&self.path(owner)?).map(|_| ()).map_err(internal)
    }
    fn existing(&self, owner: &str) -> ApiResult<[u8; 32]> {
        let path = self.path(owner)?;
        if !path.is_file() {
            return Err(internal("Account encryption key unavailable"));
        }
        key(&path).map_err(internal)
    }
    pub fn encode(&self, owner: &str, kind: &str, id: &str, value: &Value) -> ApiResult<String> {
        Ok(STANDARD.encode(seal(
            &self.existing(owner)?,
            &format!("{owner}:{kind}:{id}"),
            &serde_json::to_vec(value).map_err(internal)?,
        )?))
    }
    pub fn decode(&self, owner: &str, kind: &str, id: &str, value: &str) -> ApiResult<Value> {
        let bytes = STANDARD.decode(value).map_err(internal)?;
        serde_json::from_slice(&open(
            &self.existing(owner)?,
            &format!("{owner}:{kind}:{id}"),
            &bytes,
        )?)
        .map_err(internal)
    }
    pub fn encrypt_file(&self, owner: &str, id: &str, bytes: &[u8]) -> ApiResult<Vec<u8>> {
        seal(&self.existing(owner)?, &format!("{owner}:file:{id}"), bytes)
    }
    pub fn decrypt_file(&self, owner: &str, id: &str, bytes: &[u8]) -> ApiResult<Vec<u8>> {
        open(&self.existing(owner)?, &format!("{owner}:file:{id}"), bytes)
    }
    pub fn destroy(&self, owner: &str) -> ApiResult<()> {
        match std::fs::remove_file(self.path(owner)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(internal(e)),
        }
    }
}
