use super::*;
use sha2::{Digest, Sha256};

pub fn list(dir: &Path) -> Result<Value, String> {
    let db = crate::open(dir).map_err(|e| e.to_string())?;
    let read = || -> rusqlite::Result<Vec<Value>> {
        let mut stmt = db.prepare("SELECT id,label,media FROM qq_stickers ORDER BY rowid DESC")?;
        stmt.query_map([], |r| {
            Ok(json!({"id":string(r,0)?,"label":string(r,1)?,"media":string(r,2)?}))
        })?
        .collect()
    };
    read()
        .map(|items| json!({"items":items}))
        .map_err(|_| "无法读取表情库".to_owned())
}

pub fn add(dir: &Path, media: &str, label: &str, bytes: &[u8]) -> Result<Value, String> {
    let label = label.trim();
    if !(1..=16).contains(&label.chars().count()) || !label.chars().all(char::is_alphanumeric) {
        return Err("表情名称限 1 至 16 个汉字、字母或数字".into());
    }
    let db = crate::open(dir).map_err(|e| e.to_string())?;
    let digest = Sha256::digest(bytes);
    let changed = db.execute("INSERT OR IGNORE INTO qq_stickers(media,label,digest) SELECT ?,?,? WHERE (SELECT count(*) FROM qq_stickers)<24",
        params![media,label,&digest[..]]).map_err(|_| "保存表情失败")?;
    if changed == 0 {
        return Err("图片或名称已收藏，或表情库已满（24 张）".into());
    }
    Ok(json!({"ok":true}))
}

pub fn remove(dir: &Path, id: &str) -> Result<Value, String> {
    let db = crate::open(dir).map_err(|e| e.to_string())?;
    db.execute("DELETE FROM qq_stickers WHERE id=?", [id])
        .map_err(|_| "移除表情失败")?;
    Ok(json!({"ok":true}))
}

pub fn resolve(
    dir: &Path,
    id: &str,
    read: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Option<Vec<u8>> {
    let db = crate::open(dir).ok()?;
    let media: String = db
        .query_row("SELECT media FROM qq_stickers WHERE id=?", [id], |r| {
            r.get(0)
        })
        .ok()?;
    let bytes = read(&media).ok()?;
    let digest = Sha256::digest(&bytes);
    let valid: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM qq_stickers WHERE id=? AND media=? AND digest=?)",
            params![id, media, &digest[..]],
            |r| r.get(0),
        )
        .ok()?;
    valid.then_some(bytes)
}
