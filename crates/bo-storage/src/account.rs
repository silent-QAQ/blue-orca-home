//! Encrypted remote-account session credentials and public account profile.
//! Plaintext tokens never touch SQLite.
use crate::{Error, MIGRATIONS, open};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::path::Path;

pub const ACCESS_TOKEN: &str = "access_token";
pub const REFRESH_TOKEN: &str = "refresh_token";
const PROFILE_KEY: &str = "account_profile_json";
const SERVER_KEY: &str = "account_server";
const GROUP_KEY: &str = "account_selected_group";

fn db(dir: &Path) -> Result<rusqlite::Connection, Error> {
    let db = open(dir)?;
    let schema: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if schema != MIGRATIONS.len() as i64 {
        return Err(Error::InvalidFormat);
    }
    Ok(db)
}

pub fn secret(dir: &Path, key: &str) -> Result<Option<Vec<u8>>, Error> {
    Ok(db(dir)?
        .query_row(
            "SELECT cipher FROM account_secrets WHERE key=?",
            [key],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn put_secret(dir: &Path, key: &str, cipher: &[u8]) -> Result<(), Error> {
    db(dir)?.execute(
        "INSERT INTO account_secrets(key,cipher) VALUES(?,?)
         ON CONFLICT(key) DO UPDATE SET cipher=excluded.cipher, updated_at=CURRENT_TIMESTAMP",
        params![key, cipher],
    )?;
    Ok(())
}

pub fn clear_secrets(dir: &Path) -> Result<(), Error> {
    db(dir)?.execute("DELETE FROM account_secrets", [])?;
    Ok(())
}

fn setting(dir: &Path, key: &str) -> Result<Option<String>, Error> {
    Ok(db(dir)?
        .query_row("SELECT value FROM app_settings WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

fn set_setting(dir: &Path, key: &str, value: &str) -> Result<(), Error> {
    db(dir)?.execute(
        "INSERT INTO app_settings(key,value) VALUES(?,?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn clear_setting(dir: &Path, key: &str) -> Result<(), Error> {
    db(dir)?.execute("DELETE FROM app_settings WHERE key=?", [key])?;
    Ok(())
}

pub fn server(dir: &Path) -> Result<Option<String>, Error> {
    setting(dir, SERVER_KEY)
}

pub fn selected_group(dir: &Path) -> Result<Option<String>, Error> {
    setting(dir, GROUP_KEY)
}

pub fn set_selected_group(dir: &Path, group: &str) -> Result<(), Error> {
    set_setting(dir, GROUP_KEY, group)
}

pub fn set_server(dir: &Path, server: &str) -> Result<(), Error> {
    set_setting(dir, SERVER_KEY, server)
}

pub fn profile(dir: &Path) -> Result<Option<Value>, Error> {
    let raw = setting(dir, PROFILE_KEY)?;
    match raw {
        Some(text) => Ok(Some(serde_json::from_str(&text).unwrap_or(Value::Null))),
        None => Ok(None),
    }
}

pub fn set_profile(dir: &Path, value: &Value) -> Result<(), Error> {
    set_setting(dir, PROFILE_KEY, &value.to_string())
}

pub fn clear_profile(dir: &Path) -> Result<(), Error> {
    clear_setting(dir, PROFILE_KEY)?;
    clear_setting(dir, SERVER_KEY)?;
    Ok(())
}
