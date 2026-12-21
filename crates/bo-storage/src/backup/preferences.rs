//! Imported text preferences stay inert in the main DB until the user approves
//! the exact installed package. No plugin code, KV, credentials or grants here.
use super::*;
const SLOT: &str = "pending_plugin_preferences";

pub(super) fn validate(row: &Value) -> Result<()> {
    let id = row["id"].as_str().ok_or(Invalid)?;
    let digest = row["sha256"].as_str().ok_or(Invalid)?;
    let settings = row["settings"].as_object().ok_or(Invalid)?;
    if !(1..=64).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        || settings.len() > 16
        || settings.is_empty()
        || row.as_object().is_none_or(|o| o.len() != 3)
    {
        return Err(Invalid);
    }
    for (name, val) in settings {
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || [
                "key",
                "pass",
                "secret",
                "token",
                "cookie",
                "credential",
                "auth",
                "bearer",
            ]
            .iter()
            .any(|s| lower.contains(s))
            || val
                .as_str()
                .is_none_or(|s| s.len() > 512 || s.contains('\0'))
        {
            return Err(Invalid);
        }
    }
    Ok(())
}

pub(super) fn store(db: &Connection, rows: &[Value]) -> Result<()> {
    if rows.len() > 128 {
        return Err(Limit);
    }
    let data = serde_json::to_string(rows).map_err(|_| Invalid)?;
    if data.len() > 2 * 1024 * 1024 {
        return Err(Limit);
    }
    db.execute("INSERT INTO app_settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [SLOT,&data])?;
    Ok(())
}

pub(super) fn load(db: &Connection) -> Result<Vec<Value>> {
    let raw: String = db.query_row(
        "SELECT coalesce((SELECT value FROM app_settings WHERE key=?1),'[]')",
        [SLOT],
        |r| r.get(0),
    )?;
    let rows: Vec<Value> = serde_json::from_str(&raw).map_err(|_| Invalid)?;
    for row in &rows {
        validate(row)?;
    }
    Ok(rows)
}

pub fn pending(dir: &Path) -> std::result::Result<Value, String> {
    let db = crate::open(dir).map_err(|_| "备份设置不可读")?;
    load(&db).map(Value::Array).map_err(|err| err.to_string())
}

pub fn dismiss(dir: &Path, id: &str, digest: &str) -> std::result::Result<Value, String> {
    let mut db = crate::open(dir).map_err(|_| "备份设置不可读")?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| "备份设置不可用")?;
    let mut items = load(&tx).map_err(|err| err.to_string())?;
    let original = items.len();
    items.retain(|item| item["id"] != id || item["sha256"] != digest);
    if items.len() == original {
        return Err("待恢复的设置已变更".into());
    }
    store(&tx, &items).map_err(|err| err.to_string())?;
    tx.commit().map_err(|_| "保存待恢复列表失败")?;
    Ok(json!({"ok":true}))
}
