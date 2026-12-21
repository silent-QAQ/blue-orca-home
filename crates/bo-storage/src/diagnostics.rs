//! Support reports use a closed set of fields. Never export raw application logs,
//! settings, IDs, exception strings or SQL text, even on partial failure.
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{env::consts, path::Path, time::Duration};

const LOG_FILE: &str = "diagnostics.sqlite3";
const LIMIT: i64 = 1000;
const DAYS: i64 = 14;

/// Stable numeric codes in the local log. No free-form event data is accepted.
#[derive(Clone, Copy)]
#[repr(i64)]
pub enum Event {
    Service = 1,
    Chat = 2,
    Model = 3,
    Channel = 4,
    Settings = 5,
    Tool = 6,
    Speech = 7,
    SpeechConfig = 8,
    SpeechAccess = 9,
    SpeechNetwork = 10,
    SpeechAudio = 11,
}

impl Event {
    fn label(code: i64) -> Option<&'static str> {
        use Event::*;
        [
            (Service, "service"),
            (Chat, "chat"),
            (Model, "model"),
            (Channel, "channel"),
            (Settings, "settings"),
            (Tool, "tool"),
            (Speech, "speech"),
            (SpeechConfig, "speech_config"),
            (SpeechAccess, "speech_access"),
            (SpeechNetwork, "speech_network"),
            (SpeechAudio, "speech_audio"),
        ]
        .into_iter()
        .find_map(|(event, label)| (event as i64 == code).then_some(label))
    }
}

fn connect(path: &Path, write: bool) -> rusqlite::Result<Connection> {
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

/// Call on a blocking worker. A failed log write must not fail a user operation.
pub fn record(dir: &Path, event: Event, ok: bool) {
    let _ = append(dir, event, ok);
}

// Separate storage keeps activity metadata out of the primary database and its backups.
fn append(dir: &Path, event: Event, ok: bool) -> rusqlite::Result<()> {
    let mut db = connect(&dir.join(LOG_FILE), true)?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS events (
            seq INTEGER PRIMARY KEY, minute INTEGER NOT NULL,
            kind INTEGER NOT NULL, ok INTEGER NOT NULL CHECK(ok IN (0,1))
        ) STRICT;",
    )?;
    tx.execute(
        "INSERT INTO events(minute,kind,ok) VALUES(unixepoch()/60,?1,?2)",
        params![event as i64, ok],
    )?;
    tx.execute(
        "DELETE FROM events WHERE seq <= last_insert_rowid()-?1
         OR minute < unixepoch()/60-?2 OR minute > unixepoch()/60",
        params![LIMIT, DAYS * 1440],
    )?;
    tx.commit()
}

fn recent(dir: &Path) -> rusqlite::Result<Vec<Value>> {
    let db = connect(&dir.join(LOG_FILE), false)?;
    let mut query = db.prepare(
        "SELECT minute,kind,ok FROM events
         WHERE minute BETWEEN unixepoch()/60-?1 AND unixepoch()/60 AND ok IN (0,1)
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let mut rows = query.query(params![DAYS * 1440, LIMIT])?;
    let mut events = Vec::new();
    while let Some(row) = rows.next()? {
        // Decode only numeric values, and reconstruct labels from the allowlist.
        let Some(kind) = Event::label(row.get(1)?) else {
            continue;
        };
        let minute: i64 = row.get(0)?;
        let ok: bool = row.get(2)?;
        events.push(json!({"minute":minute, "kind":kind, "ok":ok}));
    }
    Ok(events)
}

fn summary(dir: &Path) -> rusqlite::Result<Value> {
    let mut db = connect(&dir.join("orca.sqlite3"), false)?;
    let tx = db.transaction()?;
    let schema: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let mut storage = json!({"schema":schema, "expected_schema":super::MIGRATIONS.len()});
    if schema == super::MIGRATIONS.len() as i64 {
        storage["counts"] = tx.query_row(
            "SELECT (SELECT count(*) FROM providers WHERE enabled=1),
                    (SELECT count(*) FROM models), (SELECT count(*) FROM sessions),
                    (SELECT count(*) FROM messages), (SELECT count(*) FROM chat_unindexed),
                    (SELECT count(*) FROM tool_runs WHERE ok=0),
                    (SELECT count(*) FROM tool_runs WHERE ok IS NULL)",
            [],
            |row| {
                let count = |i: usize| row.get::<_, i64>(i);
                Ok(json!({
                    "enabled_providers": count(0)?, "models": count(1)?,
                    "sessions": count(2)?, "messages": count(3)?,
                    "unindexed": count(4)?, "failed_tools": count(5)?,
                    "unfinished_tools": count(6)?
                }))
            },
        )?;
    }
    Ok(storage)
}

/// Read-only export. Do not create, initialize or upgrade the user's database here.
pub fn report(dir: &Path) -> Result<Value, String> {
    let storage = summary(dir).map_err(|_| "无法读取诊断统计，请检查数据目录和数据库状态")?;
    let (state, logs) = match dir.join(LOG_FILE).try_exists() {
        Ok(false) => ("empty", Vec::new()),
        Ok(true) => match recent(dir) {
            Ok(logs) => ("ok", logs),
            Err(_) => ("unavailable", Vec::new()),
        },
        Err(_) => ("unavailable", Vec::new()),
    };
    Ok(json!({
        "format": 1, "version": env!("CARGO_PKG_VERSION"),
        "os": consts::OS, "arch": consts::ARCH, "sqlite": rusqlite::version(),
        "storage": storage, "log_state": state, "logs": logs,
        "retention": {"days": DAYS, "limit": LIMIT}
    }))
}
