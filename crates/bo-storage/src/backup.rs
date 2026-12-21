//! Portable backups use only host-defined projections, never SQL or a foreign database.
//! Call from a blocking worker. The caller supplies the private application root.
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Mutex,
};

mod legacy;
mod media;
mod package;
pub mod preferences;
#[cfg(test)]
mod tests;

const EXPORT: &str = "backup-export.json";
const IMPORT: &str = "backup-import.json";
const BEFORE: &str = "backup-before.json";
const LEGACY: &str = "legacy-import";
const MAX: u64 = 128 * 1024 * 1024;
static TRANSFER: Mutex<()> = Mutex::new(());

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("备份格式、版本、记录或校验值无效")]
    Invalid,
    #[error("备份超过容量或记录数限制")]
    Limit,
    #[error("媒体路径、引用或内容无效，请检查备份及本机媒体")]
    Media,
    #[error("无法读写备份，请检查文件和存储空间")]
    File(#[from] io::Error),
    #[error("数据冲突或数据库不可用，操作已中止")]
    Database(#[from] rusqlite::Error),
    #[error("未识别到可导入的旧版数据，请选择含 config 或 memory 的目录")]
    Empty,
}
use Error::{Invalid, Limit};
type Result<T> = std::result::Result<T, Error>;

pub fn command(dir: &Path, req: &Value) -> std::result::Result<Value, String> {
    let _guard = TRANSFER.try_lock().map_err(|_| "已有备份任务在运行")?;
    let op = req["op"].as_str().ok_or("缺少备份操作")?;
    if op != "backup_export" && req["confirm"] != true {
        return Err("请先确认导入或恢复操作".into());
    }
    run(dir, op, None, &[]).map_err(|e| e.to_string())
}

pub fn export_with_preferences(dir: &Path, rows: &[Value]) -> std::result::Result<Value, String> {
    let _guard = TRANSFER.try_lock().map_err(|_| "已有备份任务在运行")?;
    run(dir, "backup_export", None, rows).map_err(|e| e.to_string())
}

/// Desktop-only explicit source. Never expose a filesystem path through JSON commands.
#[cfg(any(windows, target_os = "linux"))]
pub fn import_directory(dir: &Path, source: &Path) -> std::result::Result<Value, String> {
    let _guard = TRANSFER.try_lock().map_err(|_| "已有备份任务在运行")?;
    let root = source.canonicalize().map_err(|_| "旧目录不可读")?;
    let target = dir.canonicalize().map_err(|_| "数据目录不可用")?;
    if !root.is_dir() || target.starts_with(&root) || root.starts_with(&target) {
        return Err("旧目录和应用数据目录必须分开".into());
    }
    run(&target, "backup_legacy", Some(&root), &[]).map_err(|e| e.to_string())
}

fn run(dir: &Path, op: &str, source: Option<&Path>, prefs: &[Value]) -> Result<Value> {
    let dir = dir.canonicalize()?;
    let mut db = crate::open(&dir).map_err(|_| Invalid)?;
    let export = op == "backup_export";
    let tx = db.transaction_with_behavior(if export {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    let schema: usize = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if schema != crate::MIGRATIONS.len() {
        return Err(Invalid);
    }
    let input = match op {
        "backup_export" | "backup_legacy" => None,
        "backup_restore" => Some(regular_file(&dir, IMPORT)?),
        "backup_rollback" => Some(regular_file(&dir, BEFORE)?),
        _ => return Err(Invalid),
    };
    let (pending, output) = Pending::open(&dir, "backup-write.part")?;
    if export {
        let result = package::save(&tx, &dir, output, prefs)?;
        tx.commit()?;
        pending.publish(&dir.join(EXPORT))?;
        return Ok(result);
    }
    // IMMEDIATE excludes concurrent writers between the preimage and replacement.
    // The previous rollback slot survives any validation or import error.
    package::save(&tx, &dir, output, &preferences::load(&tx)?)?;
    let mut added = media::Additions::default();
    let result = if let Some(file) = input {
        tx.execute_batch(
            "DELETE FROM app_settings WHERE key GLOB 'diary_pending:*' OR key GLOB 'model_compatibility:*' OR key GLOB 'model_profile:*';
            DELETE FROM tool_runs; DELETE FROM diary_budget; DELETE FROM runtime_options;
            UPDATE delivery_receipts SET candidate=NULL,voice=NULL,archived=0;
            DELETE FROM diary_sources; DELETE FROM diaries; DELETE FROM fact_writes;
            DELETE FROM facts; DELETE FROM fact_history; DELETE FROM messages_fts;
            DELETE FROM messages; DELETE FROM sessions; DELETE FROM personas;
            DELETE FROM model_bindings; DELETE FROM models; DELETE FROM providers;",
        )?;
        package::restore(&tx, &dir, file, &mut added, op == "backup_rollback")?
    } else {
        legacy::import(&tx, &dir, &mut added, source)?
    };
    validate(&tx)?;
    pending.publish(&dir.join(BEFORE))?;
    tx.commit()?;
    added.commit();
    Ok(result)
}

fn validate(db: &Connection) -> Result<()> {
    let inconsistent: bool = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM personas WHERE id='default')
        OR EXISTS(SELECT 1 FROM sessions s LEFT JOIN personas p ON p.id=s.current_persona_id WHERE p.id IS NULL)
        OR EXISTS(SELECT 1 FROM diary_sources x JOIN messages m ON x.message_id=m.id
            JOIN diaries d ON d.id=x.diary_id WHERE d.session_id<>m.session_id OR m.seq NOT BETWEEN d.first_seq AND d.last_seq)
        OR EXISTS(SELECT 1 FROM fact_history WHERE session_id IS NOT NULL AND length(text)>100)
        OR EXISTS(SELECT 1 FROM messages WHERE type='message' AND (role NOT IN ('user','assistant') OR text IS NULL))
        OR EXISTS(SELECT 1 FROM diaries d WHERE d.valid=1 AND NOT EXISTS(SELECT 1 FROM diary_sources WHERE diary_id=d.id))",
        [], |r| r.get(0))?;
    if inconsistent {
        return Err(Invalid);
    }
    let mut stmt = db.prepare(
        "SELECT id,name,protocol,base_url,enabled,timeout_seconds,revision FROM providers",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        crate::providers::validate(&crate::providers::Provider {
            id: r.get(0)?,
            name: r.get(1)?,
            protocol: r.get(2)?,
            base_url: r.get(3)?,
            enabled: r.get(4)?,
            timeout_seconds: r.get(5)?,
            revision: r.get(6)?,
            has_key: false,
        })
        .map_err(|_| Invalid)?;
    }
    Ok(())
}

struct Pending(PathBuf);
impl Pending {
    fn open(dir: &Path, name: &str) -> Result<(Self, File)> {
        // Private scratch slots can be left behind by an interrupted operation.
        let path = dir.join(name);
        if path.try_exists()? {
            fs::remove_file(checked(dir, name, false)?)?;
        }
        let file = File::create_new(&path)?;
        Ok((Self(path), file))
    }
    fn publish(&self, path: &Path) -> Result<()> {
        fs::rename(&self.0, path)?;
        Ok(())
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// Reject links (including intermediate links and Windows junctions), dot segments,
// absolute paths, NTFS streams and device names before touching any child.
fn component(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    !s.is_empty()
        && s.len() <= 160
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        && !matches!(stem.as_str(), "NUL" | "CON" | "AUX" | "PRN")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn checked(root: &Path, relative: &str, create_dirs: bool) -> Result<PathBuf> {
    let mut current = root.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        if !component(part) {
            return Err(Error::Media);
        }
        current.push(part);
        let directory = parts.peek().is_some();
        if create_dirs && directory && !current.try_exists()? {
            fs::create_dir(&current)?;
        }
        if create_dirs && !directory && !current.try_exists()? {
            return Ok(current);
        }
        let meta = current.symlink_metadata()?;
        if meta.is_symlink() || (directory && !meta.is_dir()) || current.canonicalize()? != current
        {
            return Err(Error::Media);
        }
    }
    Ok(current)
}

fn regular_file(root: &Path, relative: &str) -> Result<File> {
    let path = checked(root, relative, false)?;
    if !path.is_file() {
        return Err(Invalid);
    }
    Ok(File::open(path)?)
}

fn read_limited(root: &Path, relative: &str, max: u64) -> Result<Vec<u8>> {
    let file = regular_file(root, relative)?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Limit);
    }
    Ok(bytes)
}
