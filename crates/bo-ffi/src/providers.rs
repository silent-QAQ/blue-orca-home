use bo_storage::providers::{self, Provider, ProviderError, SecretUpdate};
use std::path::Path;

#[derive(uniffi::Record)]
pub struct ConnectionInfo {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub enabled: bool,
    pub timeout_seconds: u16,
    pub revision: i64,
    pub has_key: bool,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ConnectionError {
    #[error("Invalid configuration")]
    Invalid,
    #[error("Reload before editing")]
    Conflict,
    #[error("Replace or clear key")]
    KeyRequired,
    #[error("Cannot use device key")]
    KeyUnavailable,
    #[error("Storage unavailable")]
    Unavailable,
}
impl From<ProviderError> for ConnectionError {
    fn from(e: ProviderError) -> Self {
        match e {
            ProviderError::Invalid => Self::Invalid,
            ProviderError::Conflict => Self::Conflict,
            ProviderError::KeyRequired => Self::KeyRequired,
            ProviderError::Storage(_) => Self::Unavailable,
        }
    }
}
fn directory(path: &str) -> Result<&Path, ConnectionError> {
    let dir = Path::new(path);
    if !dir.is_absolute() {
        return Err(ConnectionError::Unavailable);
    }
    Ok(dir)
}

#[uniffi::export]
pub fn list_connections(path: String) -> Result<Vec<ConnectionInfo>, ConnectionError> {
    let _access = bo_session::try_profile_access().ok_or(ConnectionError::Unavailable)?;
    Ok(providers::list(directory(&path)?)?
        .into_iter()
        .map(|p| ConnectionInfo {
            id: p.id,
            name: p.name,
            protocol: p.protocol,
            base_url: p.base_url,
            enabled: p.enabled,
            timeout_seconds: p.timeout_seconds,
            revision: p.revision,
            has_key: p.has_key,
        })
        .collect())
}

// Synchronous and scoped to this call. The platform never hands its master key to Rust.
#[uniffi::export(callback_interface)]
pub trait DeviceKey {
    fn seal(&self, context: Vec<u8>) -> Option<Vec<u8>>;
    fn check(&self, context: Vec<u8>, envelope: Vec<u8>) -> bool;
}
fn context(info: &ConnectionInfo) -> Vec<u8> {
    format!(
        "bo-provider-v1\0{}\0{}\0{}",
        info.id, info.protocol, info.base_url
    )
    .into_bytes()
}

#[uniffi::export]
pub fn save_connection(
    path: String,
    info: ConnectionInfo,
    clear: bool,
    replace: bool,
    key: Box<dyn DeviceKey>,
) -> Result<(), ConnectionError> {
    let _access = bo_session::try_profile_access().ok_or(ConnectionError::Unavailable)?;
    let dir = directory(&path)?;
    let change = match (clear, replace) {
        (true, true) => return Err(ConnectionError::Invalid),
        (true, false) => SecretUpdate::Clear,
        (false, false) => SecretUpdate::Keep,
        (false, true) => SecretUpdate::Replace(
            key.seal(context(&info))
                .ok_or(ConnectionError::KeyUnavailable)?,
        ),
    };
    let p = Provider {
        id: info.id,
        name: info.name,
        protocol: info.protocol,
        base_url: info.base_url,
        enabled: info.enabled,
        timeout_seconds: info.timeout_seconds,
        revision: info.revision,
        has_key: info.has_key,
    };
    Ok(providers::save(dir, &p, change)?)
}

#[uniffi::export]
pub fn check_connection_key(
    path: String,
    info: ConnectionInfo,
    key: Box<dyn DeviceKey>,
) -> Result<bool, ConnectionError> {
    let _access = bo_session::try_profile_access().ok_or(ConnectionError::Unavailable)?;
    let sealed = providers::sealed_key(directory(&path)?, &info.id, info.revision)?;
    Ok(sealed.is_some_and(|bytes| key.check(context(&info), bytes)))
}

#[uniffi::export]
pub fn delete_connection(path: String, id: String, revision: i64) -> Result<(), ConnectionError> {
    let _access = bo_session::try_profile_access().ok_or(ConnectionError::Unavailable)?;
    Ok(providers::delete(directory(&path)?, &id, revision)?)
}
