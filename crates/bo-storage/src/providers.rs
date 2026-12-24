//! Public connection metadata and platform-sealed credentials. No plaintext key input.
use crate::{Error, MIGRATIONS, open};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use std::path::Path;

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub enabled: bool,
    pub timeout_seconds: u16,
    /// Zero is insert-only. Existing rows start at one.
    pub revision: i64,
    pub has_key: bool,
}

pub enum SecretUpdate {
    Keep,
    Replace(Vec<u8>),
    Clear,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("Invalid configuration")]
    Invalid,
    #[error("Address or protocol changed")]
    KeyRequired,
    #[error("Connection modified or removed")]
    Conflict,
    #[error("Storage error")]
    Storage(#[from] Error),
}
impl From<rusqlite::Error> for ProviderError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Storage(e.into())
    }
}
use ProviderError::{Conflict, Invalid, KeyRequired};

type Result<T> = std::result::Result<T, ProviderError>;

fn db(dir: &Path) -> Result<Connection> {
    let db = open(dir)?;
    let schema: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if schema != MIGRATIONS.len() as i64 {
        return Err(Error::InvalidFormat.into());
    }
    Ok(db)
}

pub(crate) fn validate(p: &Provider) -> Result<()> {
    let token = |s: &str| {
        (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !token(&p.id)
        || !token(&p.protocol)
        || p.name.trim().is_empty()
        || p.name.chars().count() > 80
        || p.name.chars().any(char::is_control)
        || !(1..=600).contains(&p.timeout_seconds)
        || !(0..i64::MAX).contains(&p.revision)
    {
        return Err(Invalid);
    }
    let raw = &p.base_url;
    if raw.len() > 2048
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Invalid);
    }
    let url = url::Url::parse(raw).map_err(|_| Invalid)?;
    let authority = raw
        .split_once("://")
        .ok_or(Invalid)?
        .1
        .split('/')
        .next()
        .ok_or(Invalid)?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.has_host()
        || authority.is_empty()
        || authority.contains('@')
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(Invalid);
    }
    Ok(())
}

fn read(row: &Row<'_>) -> rusqlite::Result<Provider> {
    Ok(Provider {
        id: row.get(0)?,
        name: row.get(1)?,
        protocol: row.get(2)?,
        base_url: row.get(3)?,
        enabled: row.get(4)?,
        timeout_seconds: row.get(5)?,
        revision: row.get(6)?,
        has_key: row.get(7)?,
    })
}

pub fn list(dir: &Path) -> Result<Vec<Provider>> {
    let db = db(dir)?;
    let mut query = db.prepare("SELECT id,name,protocol,base_url,enabled,timeout_seconds,revision,api_key_cipher IS NOT NULL FROM providers ORDER BY rowid DESC")?;
    Ok(query
        .query_map([], read)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn sealed_key(dir: &Path, id: &str, revision: i64) -> Result<Option<Vec<u8>>> {
    db(dir)?
        .query_row(
            "SELECT api_key_cipher FROM providers WHERE id=? AND revision=?",
            params![id, revision],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Conflict)
}

pub fn save(dir: &Path, p: &Provider, change: SecretUpdate) -> Result<()> {
    save_with_models(dir, p, change, &[]).map(|_| ())
}

/// Connection and catalog are committed together; existing models and bindings keep their IDs.
pub fn save_with_models(
    dir: &Path,
    p: &Provider,
    change: SecretUpdate,
    models: &[&str],
) -> Result<usize> {
    validate(p)?;
    let keep = matches!(change, SecretUpdate::Keep);
    let cipher = match change {
        SecretUpdate::Replace(bytes) if (30..=4125).contains(&bytes.len()) && bytes[0] == 1 => {
            Some(bytes)
        }
        SecretUpdate::Replace(_) => return Err(Invalid),
        _ => None,
    };
    let mut db = db(dir)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if p.revision == 0 {
        if tx.execute("INSERT INTO providers(id,name,protocol,base_url,enabled,timeout_seconds,api_key_cipher) VALUES(?,?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING", params![p.id,p.name.trim(),p.protocol,p.base_url,p.enabled,p.timeout_seconds,cipher])? != 1 { return Err(Conflict); }
    } else {
        let needs_key: bool = tx.query_row("SELECT api_key_cipher IS NOT NULL AND (protocol<>? OR base_url<>?) FROM providers WHERE id=? AND revision=?",params![p.protocol,p.base_url,p.id,p.revision], |r| r.get(0)).optional()?.ok_or(Conflict)?;
        if keep && needs_key {
            return Err(KeyRequired);
        }
        if tx.execute("UPDATE providers SET name=?,protocol=?,base_url=?,enabled=?,timeout_seconds=?,api_key_cipher=CASE WHEN ? THEN api_key_cipher ELSE ? END,revision=revision+1,updated_at=CURRENT_TIMESTAMP WHERE id=? AND revision=?",params![p.name.trim(),p.protocol,p.base_url,p.enabled,p.timeout_seconds,keep,cipher,p.id,p.revision])? != 1 { return Err(Conflict); }
    }
    let mut added = 0;
    for name in models {
        if name.trim().is_empty()
            || name.chars().count() > 256
            || name.chars().any(char::is_control)
        {
            return Err(Invalid);
        }
        added += tx.execute("INSERT INTO models(id,provider_id,name) VALUES(lower(hex(randomblob(16))),?,?) ON CONFLICT(provider_id,name) DO NOTHING", params![p.id,name])?;
    }
    tx.commit()?;
    Ok(added)
}

pub fn delete(dir: &Path, id: &str, revision: i64) -> Result<()> {
    let mut connection = db(dir)?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM app_settings WHERE key IN (
        SELECT 'model_compatibility:' || id FROM models WHERE provider_id=?1
        UNION ALL SELECT 'model_profile:' || id FROM models WHERE provider_id=?1)",
        [id],
    )?;
    if tx.execute(
        "DELETE FROM providers WHERE id=? AND revision=?",
        params![id, revision],
    )? != 1
    {
        return Err(Conflict);
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use SecretUpdate::*;
    fn draft() -> Provider {
        Provider {
            id: "demo".into(),
            name: "测试".into(),
            protocol: "openai-compatible".into(),
            base_url: "https://example.invalid/v1".into(),
            enabled: true,
            timeout_seconds: 60,
            revision: 0,
            has_key: false,
        }
    }
    #[test]
    fn key_retention_replacement_clearing_and_stale_writes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        crate::initialize(dir).unwrap();
        let mut p = draft();
        save(dir, &p, Replace(vec![1; 45])).unwrap();
        assert!(matches!(save(dir, &p, Clear), Err(Conflict)));
        p = list(dir).unwrap().remove(0);
        assert!(p.has_key);
        p.enabled = false;
        p.name = "新名称".into();
        p.has_key = false;
        save(dir, &p, Keep).unwrap();
        assert_eq!(sealed_key(dir, &p.id, 2).unwrap(), Some(vec![1; 45]));
        assert!(matches!(save(dir, &p, Clear), Err(Conflict)));
        assert!(matches!(delete(dir, &p.id, 1), Err(Conflict)));
        p = list(dir).unwrap().remove(0);
        assert!(!p.enabled);
        assert_eq!(p.name, "新名称");
        p.protocol = "custom".into();
        assert!(matches!(save(dir, &p, Keep), Err(KeyRequired)));
        p.protocol = draft().protocol;
        p.base_url.push_str("/new");
        assert!(matches!(save(dir, &p, Keep), Err(KeyRequired)));
        let mut replacement = vec![2; 50];
        replacement[0] = 1;
        save(dir, &p, Replace(replacement.clone())).unwrap();
        assert_eq!(sealed_key(dir, &p.id, 3).unwrap(), Some(replacement));
        p.revision = 3;
        p.enabled = true;
        p.protocol = "other".into();
        save(dir, &p, Clear).unwrap();
        assert_eq!(sealed_key(dir, &p.id, 4).unwrap(), None);
        delete(dir, &p.id, 4).unwrap();
        assert!(list(dir).unwrap().is_empty());
        assert!(matches!(save(dir, &p, Keep), Err(Conflict)));
    }
    #[test]
    fn rejects_unsafe_urls_and_invalid_fields() {
        for base_url in [
            "ftp://host",
            "https://a:b@host",
            "https://host?key=mock",
            "https://host/#frag",
            "https:///host",
            "http://",
            "https://a b",
            "https://h:0",
        ] {
            assert!(
                validate(&Provider {
                    base_url: base_url.into(),
                    ..draft()
                })
                .is_err()
            );
        }
        for p in [
            Provider {
                name: "  ".into(),
                ..draft()
            },
            Provider {
                protocol: "?".into(),
                ..draft()
            },
            Provider {
                timeout_seconds: 601,
                ..draft()
            },
        ] {
            assert!(validate(&p).is_err());
        }
    }
    #[test]
    fn two_editors_cannot_both_commit_the_same_revision() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        crate::initialize(dir).unwrap();
        save(dir, &draft(), Keep).unwrap();
        let p = list(dir).unwrap().remove(0);
        std::thread::scope(|s| {
            let a = s.spawn(|| save(dir, &p, Keep));
            let b = s.spawn(|| save(dir, &p, Clear));
            assert!(matches!(
                (a.join().unwrap(), b.join().unwrap()),
                (Ok(()), Err(Conflict)) | (Err(Conflict), Ok(()))
            ));
        });
    }
}
