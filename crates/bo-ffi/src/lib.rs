uniffi::setup_scaffolding!();
mod providers;
mod runtime;

/// Return a copy owned by the caller across the UniFFI boundary.
#[uniffi::export]
pub fn version() -> String {
    core_api::version().to_owned()
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum StorageError {
    #[error("Storage unavailable")]
    Unavailable,
    #[error("Newer database version")]
    UpgradeRequired,
}

#[derive(uniffi::Record)]
pub struct StorageStatus {
    pub schema: u32,
    pub created_at: i64,
}

#[uniffi::export]
pub fn initialize_storage(data_dir: String) -> Result<StorageStatus, StorageError> {
    let dir = std::path::Path::new(&data_dir);
    if !dir.is_absolute() {
        return Err(StorageError::Unavailable);
    }
    let info = bo_storage::initialize(dir).map_err(|error| match error {
        bo_storage::Error::UnsupportedVersion => StorageError::UpgradeRequired,
        _ => StorageError::Unavailable,
    })?;
    bo_session::start_memory_worker(dir);
    Ok(StorageStatus {
        schema: info.schema,
        created_at: info.created_at,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reports_same_version_as_cli() {
        assert_eq!(super::version(), core_api::version());
    }
}
