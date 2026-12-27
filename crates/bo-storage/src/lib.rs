#![forbid(unsafe_code)]

use rusqlite::{Connection, TransactionBehavior};
use std::{fs, path::Path, time::Duration};

pub mod archive;
pub mod backup;
pub mod chat;
pub mod diagnostics;
pub mod diary;
pub mod providers;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_initial.sql"),
    include_str!("../migrations/002_providers.sql"),
    include_str!("../migrations/003_chat.sql"),
    include_str!("../migrations/004_runtime.sql"),
    include_str!("../migrations/005_reindex_han_tokens.sql"),
    include_str!("../migrations/006_routes_memory.sql"),
    include_str!("../migrations/007_delivery.sql"),
    include_str!("../migrations/008_account.sql"),
    concat!(
        include_str!("../migrations/009_retire_account.sql"),
        include_str!("../migrations/retire_relay_provider.sql"),
    ),
    include_str!("../migrations/010_autonomy.sql"),
    include_str!("../migrations/011_community.sql"),
    include_str!("../migrations/012_stickers.sql"),
    include_str!("../migrations/013_study_notes.sql"),
    include_str!("../migrations/014_image_turns.sql"),
    include_str!("../migrations/015_community_receipts.sql"),
    include_str!("../migrations/016_daily_plans.sql"),
    include_str!("../migrations/017_share_study_notes.sql"),
    include_str!("../migrations/018_image_descriptions.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("无法创建数据目录")]
    Directory(#[from] std::io::Error),
    #[error("本地数据库不可用，请检查存储空间或文件状态")]
    Database(#[from] rusqlite::Error),
    #[error("本地数据版本较新，请升级应用")]
    UnsupportedVersion,
    #[error("数据库格式不匹配")]
    InvalidFormat,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StorageInfo {
    pub schema: u32,
    pub created_at: i64,
}

/// Call from a blocking worker. The connection is scoped to startup.
pub fn initialize(dir: &Path) -> Result<StorageInfo, Error> {
    fs::create_dir_all(dir)?;
    let mut db = open(dir)?;
    migrate(&mut db, MIGRATIONS)
}

fn open(dir: &Path) -> Result<Connection, Error> {
    let db = Connection::open(dir.join("orca.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(
        None,
        "cache_size",
        if cfg!(target_os = "android") {
            -2000
        } else {
            -4000
        },
    )?;
    let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if mode != "wal" {
        return Err(Error::InvalidFormat);
    }
    db.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(db)
}

fn migrate(db: &mut Connection, steps: &[&str]) -> Result<StorageInfo, Error> {
    // Serialize version checks with other openers. Any error drops the transaction.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < 0 || version as usize > steps.len() {
        return Err(Error::UnsupportedVersion);
    }
    if version == 0
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(Error::InvalidFormat);
    }
    for (index, sql) in steps.iter().enumerate().skip(version as usize) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", index + 1)?;
    }
    let created_at = tx.query_row(
        "SELECT CAST(value AS INTEGER) FROM app_settings WHERE key='storage_created_at'",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    if created_at <= 0 {
        return Err(Error::InvalidFormat);
    }
    tx.commit()?;
    Ok(StorageInfo {
        schema: steps.len() as u32,
        created_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn fresh_database_reopens_without_losing_rows() {
        let root = tempdir().unwrap();
        let dir = root.path().join("数据 目录");
        let info = initialize(&dir).unwrap();
        assert_eq!(info.schema as usize, MIGRATIONS.len());
        let path = dir.join("orca.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute("INSERT INTO sessions(id, title) VALUES('test', '保留')", [])
            .unwrap();
        drop(db);
        assert_eq!(initialize(&dir).unwrap(), info);
        let db = Connection::open(path).unwrap();
        assert_eq!(
            db.query_row("SELECT title FROM sessions", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "保留"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM messages_fts", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn v1_upgrade_preserves_sessions_and_creation_time() {
        let root = tempdir().unwrap();
        let mut db = open(root.path()).unwrap();
        let old = migrate(&mut db, &MIGRATIONS[..1]).unwrap();
        db.execute(
            "INSERT INTO sessions(id,title) VALUES('old','历史对话')",
            [],
        )
        .unwrap();
        drop(db);
        let new = initialize(root.path()).unwrap();
        assert_eq!(new.created_at, old.created_at);
        assert_eq!(new.schema as usize, MIGRATIONS.len());
        let db = open(root.path()).unwrap();
        assert!(db.table_exists(None, "providers").unwrap());
        assert_eq!(
            db.query_row("SELECT title FROM sessions WHERE id='old'", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "历史对话"
        );
    }

    #[test]
    fn v8_upgrade_removes_relay_credentials_but_keeps_manual_routes() {
        let root = tempdir().unwrap();
        let mut db = open(root.path()).unwrap();
        migrate(&mut db, &MIGRATIONS[..8]).unwrap();
        db.execute_batch(
            "INSERT INTO account_secrets(key,cipher) VALUES ('access_token',X'01'),('refresh_token',X'02');
             INSERT INTO app_settings VALUES ('account_server','old'),('account_profile_json','{}'),
                 ('account_selected_group','group'),('model_profile:r','{}'),('model_compatibility:r','{}');
             INSERT INTO providers(id,name,protocol,base_url,enabled,api_key_cipher) VALUES
                 ('dafeiyu_account','relay','openai-compatible','https://api.mcour.homes:26555/v1',1,X'01'),
                 ('manual','manual','openai-compatible','https://api.mcour.homes:26555/v1',1,X'02');
             INSERT INTO models VALUES ('r','dafeiyu_account','a'),('m','manual','a');
             INSERT INTO model_bindings VALUES ('chat','r',0),('chat','m',1);
             INSERT INTO sessions(id,title,current_persona_id) VALUES ('s','history','default');",
        )
        .unwrap();
        drop(db);
        initialize(root.path()).unwrap();
        let db = open(root.path()).unwrap();
        assert!(!db.table_exists(None, "account_secrets").unwrap());
        let clean: bool = db
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM app_settings WHERE key GLOB 'account_*'
                    OR key IN ('model_profile:r','model_compatibility:r'))
                 AND NOT EXISTS(SELECT 1 FROM providers WHERE id='dafeiyu_account')
                 AND EXISTS(SELECT 1 FROM providers WHERE id='manual' AND api_key_cipher=X'02')
                 AND EXISTS(SELECT 1 FROM sessions WHERE id='s')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(clean);
        let snapshot = chat::command(root.path(), &serde_json::json!({"op":"snapshot"})).unwrap();
        assert_eq!(snapshot["routes"]["chat"], serde_json::json!(["m"]));
    }

    #[test]
    fn later_failure_rolls_back_rows_ddl_and_intermediate_version() {
        let root = tempdir().unwrap();
        let info = initialize(root.path()).unwrap();
        let path = root.path().join("orca.sqlite3");
        let mut db = Connection::open(&path).unwrap();
        let mut steps = MIGRATIONS.to_vec();
        steps.extend([
            "UPDATE app_settings SET value='1'; CREATE TABLE scratch(id INTEGER);",
            "INSERT INTO missing VALUES (0);",
        ]);
        assert!(matches!(migrate(&mut db, &steps), Err(Error::Database(_))));
        drop(db);
        let db = Connection::open(path).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            info.schema
        );
        assert!(!db.table_exists(None, "scratch").unwrap());
        assert_eq!(initialize(root.path()).unwrap(), info);
    }

    #[test]
    fn refuses_newer_database_without_resetting_it() {
        let root = tempdir().unwrap();
        let db = Connection::open(root.path().join("orca.sqlite3")).unwrap();
        db.pragma_update(None, "user_version", 123).unwrap();
        assert!(matches!(
            initialize(root.path()),
            Err(Error::UnsupportedVersion)
        ));
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            123
        );
    }
}
