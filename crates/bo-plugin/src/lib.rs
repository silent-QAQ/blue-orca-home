//! Local plugin management, only for trusted UI requests. The model and guest
//! never receive this command surface. The host sets `session_permissions`.
//! SHA-256 covers the exact UTF-8 plugin.toml, one NUL, and raw plugin.wasm.
//! Local packages require user confirmation; market packages also require a host-pinned digest.
#![forbid(unsafe_code)]
mod package;
mod runtime;

use package::{Manifest, Package, Settings, version};
use runtime::{Invocation, Kv};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Debug, Clone, Copy)]
struct Error(&'static str);
type Result<T> = std::result::Result<T, Error>;
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self("插件数据库不可用或正忙")
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self("插件数据格式无效")
    }
}

// Bound total compilation/instantiation pressure even across separate profiles.
static SLOTS: AtomicUsize = AtomicUsize::new(4);
static CONTROL: AtomicUsize = AtomicUsize::new(2);
struct Permit(&'static AtomicUsize);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn command(dir: &Path, req: &Value) -> std::result::Result<Value, String> {
    invoke(dir, req, None)
}

type Policy = Arc<dyn Fn() -> bool + Send + Sync>;

/// Only the chat host holds this capability. Never deserialize a policy from a request.
pub fn run_guarded(
    dir: &Path,
    req: &Value,
    current: impl Fn() -> bool + Send + Sync + 'static,
) -> std::result::Result<Value, String> {
    if req["op"] != "plugin_run"
        || !req["expected_sha256"].is_string()
        || !req["expected_revision"].is_i64()
        || !current()
    {
        return Err("本次插件授权已失效".into());
    }
    invoke(dir, req, Some(Arc::new(current)))
}

fn invoke(dir: &Path, req: &Value, policy: Option<Policy>) -> std::result::Result<Value, String> {
    // Every direct UI run must carry the same snapshot guards as the chat host.
    // Without both fields, a stale management request could execute an old package.
    if req["op"] == "plugin_run"
        && (!req["expected_sha256"].is_string() || !req["expected_revision"].is_i64())
    {
        return Err("插件授权、版本或数据已变化，请刷新后重试".into());
    }
    // A full set of network calls must never block a revocation or disable.
    let slots = if matches!(req["op"].as_str(), Some("plugin_revoke" | "plugin_disable")) {
        &CONTROL
    } else {
        &SLOTS
    };
    slots
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .map_err(|_| "插件并发已满".to_owned())?;
    let _slot = Permit(slots);
    dispatch(dir, req, policy).map_err(|e| e.0.to_owned())
}

fn field<'a>(req: &'a Value, name: &str) -> Result<&'a str> {
    req[name].as_str().ok_or(Error("缺少插件请求参数"))
}

fn dispatch(dir: &Path, req: &Value, policy: Option<Policy>) -> Result<Value> {
    let authorize = || {
        if policy.as_ref().is_some_and(|check| !check()) {
            return Err(Error(
                "本轮已变更，插件结果已丢弃。已发出的网络请求无法撤回",
            ));
        }
        Ok(())
    };
    let op = field(req, "op")?;
    if op == "plugin_api" {
        return Ok(runtime::api());
    }
    if op == "plugin_preview" {
        // Parse only. No guest execution or database changes before confirmation.
        let package = Package::from_request(req)?;
        let m = package.verify()?;
        return Ok(json!({"id":m.id,"name":m.name,"version":m.version,
            "sha256":package.sha256,"permissions":m.permissions}));
    }
    let mut db = Connection::open(dir.join("plugins.sqlite3"))?;
    db.busy_timeout(Duration::from_millis(500))?;
    // Plugin execution releases the transaction and validates its revision again
    // under a write lock before publishing any result, KV or error.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 0 {
        tx.execute_batch("CREATE TABLE plugins(id TEXT PRIMARY KEY, manifest TEXT NOT NULL, wasm BLOB NOT NULL, sha256 TEXT NOT NULL, source TEXT NOT NULL, status TEXT NOT NULL, last_error TEXT, granted TEXT NOT NULL DEFAULT '[]');
          CREATE TABLE plugin_data(id TEXT PRIMARY KEY, settings TEXT NOT NULL DEFAULT '{}', kv TEXT NOT NULL DEFAULT '{}');")?;
    }
    match version {
        0 | 1 => tx.execute_batch(
            "ALTER TABLE plugin_data ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version=2;",
        )?,
        2 => (),
        _ => return Err(Error("插件数据库版本不兼容")),
    }
    let response = match op {
        "plugin_list" => list(&tx)?,
        "plugin_install" | "plugin_update" | "plugin_install_example" => {
            let sample = op == "plugin_install_example";
            let package = if sample {
                Package::from_request(&serde_json::from_str(include_str!(
                    "../examples/echo/package.json"
                ))?)?
            } else {
                Package::from_request(req)?
            };
            let source = if sample {
                "example"
            } else {
                field(req, "source")?
            };
            install(&tx, package, source, op == "plugin_update")?
        }
        _ => {
            let id = field(req, "id")?;
            let mut row = Plugin::load(&tx, id)?;
            if let Some(expected) = req.get("expected_sha256")
                && expected.as_str() != Some(&row.package.sha256)
            {
                return Err(Error("插件已更改，请刷新后重试"));
            }
            if op == "plugin_remove" {
                tx.execute("DELETE FROM plugins WHERE id=?1", [id])?;
                json!({"ok":true,"retained":true})
            } else {
                let m = row.package.verify()?;
                if m.id != id {
                    return Err(Error("插件标识不一致"));
                }
                if op == "plugin_run" {
                    let (mut data, index, input) = row.prepare(&tx, &m, req)?;
                    let original_kv = data.kv.clone();
                    let revision = revision(&tx, id)?;
                    if req
                        .get("expected_revision")
                        .is_some_and(|v| v.as_i64() != Some(revision))
                    {
                        return Err(Error("插件授权、版本或数据已变化，请重新确认"));
                    }
                    authorize()?;
                    let run =
                        |data| runtime::execute(&m, &row.package.wasm, data, Some((index, input)));
                    // Never hold the SQLite write transaction while Wasm is running.
                    // The management page may revoke or disable the plugin concurrently;
                    // that operation must be able to advance the revision immediately.
                    tx.commit()?;
                    let mut live = LiveGrant::open(dir, id, revision, &row.package.sha256)?;
                    live.policy = policy.clone();
                    data.live = Some(Arc::new(live));
                    let result = run(data);
                    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    ensure_current(&tx, id, revision, &row.package.sha256)?;
                    authorize()?;
                    let response = match result {
                        Ok((result, kv)) => {
                            // KV and management revisions are independent. A reader must
                            // never write back its old snapshot over a concurrent writer.
                            if kv != original_kv {
                                let saved: String = tx.query_row(
                                    "SELECT kv FROM plugin_data WHERE id=?1",
                                    [id],
                                    |r| r.get(0),
                                )?;
                                if serde_json::from_str::<Kv>(&saved)? != original_kv {
                                    return Err(Error(
                                        "插件数据已被其他调用更新，本次结果已丢弃。已发出的网络请求无法撤回",
                                    ));
                                }
                                tx.execute(
                                    "UPDATE plugin_data SET kv=?1 WHERE id=?2",
                                    params![serde_json::to_string(&kv)?, id],
                                )?;
                            }
                            tx.execute("UPDATE plugins SET last_error=NULL WHERE id=?1", [id])?;
                            Ok(json!({"ok":true,"result":result}))
                        }
                        Err(e) => {
                            let status = if runtime::recoverable(e) {
                                "enabled"
                            } else {
                                "faulted"
                            };
                            tx.execute(
                                "UPDATE plugins SET status=?1,last_error=?2 WHERE id=?3",
                                params![status, e.0, id],
                            )?;
                            Err(e)
                        }
                    };
                    // A run is not a management change. Keep the revision stable so
                    // multiple plugin calls advertised in one model turn can share the
                    // same registry snapshot; revoke/disable/update still changes it.
                    authorize()?;
                    tx.commit()?;
                    return response;
                }
                let result = row.action(&tx, &m, req, op)?;
                advance(&tx, id)?;
                result
            }
        }
    };
    tx.commit()?;
    Ok(response)
}

fn install(db: &Connection, package: Package, source: &str, update: bool) -> Result<Value> {
    let m = package.verify()?;
    let current: Option<(String, String)> = db
        .query_row(
            "SELECT manifest,status FROM plugins WHERE id=?1",
            [&m.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let status = match (update, current) {
        (false, Some(_)) => return Err(Error("重复插件 ID，请使用更新操作")),
        (true, None) => return Err(Error("更新的插件尚未安装")),
        (true, Some((old, status))) => {
            if !version(&m.version)?
                .cmp_precedence(&version(&Manifest::parse(&old)?.version)?)
                .is_gt()
            {
                return Err(Error("升级需要更高版本"));
            }
            if status == "disabled" {
                "disabled"
            } else {
                "enabled"
            }
        }
        (false, None) => "enabled",
    };
    runtime::execute(&m, &package.wasm, Invocation::default(), None)?;
    // Unsigned local updates must reauthorize even previously granted rights.
    db.execute("INSERT INTO plugins(id,manifest,wasm,sha256,source,status) VALUES (?1,?2,?3,?4,?5,?6)
        ON CONFLICT(id) DO UPDATE SET manifest=excluded.manifest,wasm=excluded.wasm,sha256=excluded.sha256,source=excluded.source,status=excluded.status,last_error=NULL,granted='[]'",
        params![m.id,package.text,package.wasm,package.sha256,source,status])?;
    db.execute("INSERT OR IGNORE INTO plugin_data(id) VALUES (?1)", [&m.id])?;
    advance(db, &m.id)?;
    Ok(
        json!({"ok":true,"id":m.id,"sha256":package.sha256,"permissions":m.permissions,"status":status}),
    )
}

fn list(db: &Connection) -> Result<Value> {
    let mut stmt=db.prepare("SELECT p.id,p.manifest,p.sha256,p.source,p.status,p.last_error,p.granted,d.settings,d.revision FROM plugins p JOIN plugin_data d ON p.id=d.id ORDER BY p.id")?;
    let mut rows = stmt.query([])?;
    let mut plugins = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let manifest = Manifest::parse(&row.get::<_, String>(1)?)?;
        if manifest.id != id {
            return Err(Error("插件标识不一致"));
        }
        let saved: Settings = serde_json::from_str(&row.get::<_, String>(7)?)?;
        let mut object = serde_json::to_value(&manifest)?;
        object["sha256"] = Value::String(row.get(2)?);
        object["source"] = Value::String(row.get(3)?);
        object["status"] = Value::String(row.get(4)?);
        object["last_error"] = serde_json::to_value(row.get::<_, Option<String>>(5)?)?;
        object["granted"] = serde_json::from_str(&row.get::<_, String>(6)?)?;
        object["settings"] = serde_json::to_value(manifest.settings(&saved))?;
        object["revision"] = json!(row.get::<_, i64>(8)?);
        plugins.push(object);
    }
    Ok(json!({"plugins":plugins}))
}

// Retain this counter across uninstall/reinstall. Revoking then regranting
// the same domain cannot revalidate an earlier in-flight invocation.
fn advance(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE plugin_data SET revision=revision+1 WHERE id=?1",
        [id],
    )?;
    Ok(())
}

fn revision(db: &Connection, id: &str) -> Result<i64> {
    Ok(
        db.query_row("SELECT revision FROM plugin_data WHERE id=?1", [id], |r| {
            r.get(0)
        })?,
    )
}

fn ensure_current(db: &Connection, id: &str, revision: i64, digest: &str) -> Result<()> {
    let current: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM plugins p JOIN plugin_data d ON p.id=d.id
          WHERE p.id=?1 AND d.revision=?2 AND p.sha256=?3 AND p.status='enabled')",
        params![id, revision, digest],
        |r| r.get(0),
    )?;
    if !current {
        return Err(Error("插件权限、版本或数据已更改，本次结果已丢弃"));
    }
    Ok(())
}

struct LiveGrant {
    db: Mutex<Connection>,
    id: String,
    revision: i64,
    digest: String,
    policy: Option<Policy>,
}
impl LiveGrant {
    fn open(dir: &Path, id: &str, revision: i64, digest: &str) -> Result<Self> {
        let db = Connection::open_with_flags(
            dir.join("plugins.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        Ok(Self {
            db: Mutex::new(db),
            id: id.into(),
            revision,
            digest: digest.into(),
            policy: None,
        })
    }
    fn current(&self) -> bool {
        if self.policy.as_ref().is_some_and(|check| !check()) {
            return false;
        }
        self.db
            .lock()
            .is_ok_and(|db| ensure_current(&db, &self.id, self.revision, &self.digest).is_ok())
    }
}

struct Plugin {
    package: Package,
    status: String,
    grants: Vec<String>,
}
impl Plugin {
    fn load(db: &Connection, id: &str) -> Result<Self> {
        let (package, status, grants) = db
            .query_row(
                "SELECT manifest,wasm,sha256,status,granted FROM plugins WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        Package {
                            text: r.get(0)?,
                            wasm: r.get(1)?,
                            sha256: r.get(2)?,
                        },
                        r.get(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error("未找到插件"))?;
        Ok(Self {
            package,
            status,
            grants: serde_json::from_str(&grants)?,
        })
    }
    fn action(&mut self, db: &Connection, m: &Manifest, req: &Value, op: &str) -> Result<Value> {
        let id = &m.id;
        match op {
            "plugin_grant" | "plugin_revoke" => {
                let p = field(req, "permission")?;
                if !m.permissions.iter().any(|v| v == p) {
                    return Err(Error("插件未声明此权限"));
                }
                self.grants.retain(|v| v != p);
                if op == "plugin_grant" {
                    self.grants.push(p.into());
                }
                db.execute(
                    "UPDATE plugins SET granted=?1 WHERE id=?2",
                    params![serde_json::to_string(&self.grants)?, id],
                )?;
            }
            "plugin_configure" => {
                let settings: Settings = serde_json::from_value(req["settings"].clone())?;
                if settings.values().any(|v| v.len() > 512) || settings != m.settings(&settings) {
                    return Err(Error("插件设置字段不符或文本过长"));
                }
                db.execute(
                    "UPDATE plugin_data SET settings=?1 WHERE id=?2",
                    params![serde_json::to_string(&settings)?, id],
                )?;
            }
            "plugin_disable" | "plugin_enable" | "plugin_reload" => {
                let status = if op == "plugin_disable" {
                    "disabled"
                } else {
                    runtime::execute(m, &self.package.wasm, Invocation::default(), None)?;
                    "enabled"
                };
                db.execute(
                    "UPDATE plugins SET status=?1,last_error=NULL WHERE id=?2",
                    params![status, id],
                )?;
            }
            _ => return Err(Error("未知插件命令")),
        }
        Ok(json!({"ok":true}))
    }

    fn prepare<'a>(
        &self,
        db: &Connection,
        m: &Manifest,
        req: &'a Value,
    ) -> Result<(Invocation, i32, &'a str)> {
        if self.status != "enabled" {
            return Err(Error("插件已停用或发生故障，请先启用或重载"));
        }
        let bad = Error("插件请求参数错误");
        let index = m
            .tools
            .iter()
            .position(|t| req["tool"].as_str() == Some(&t.name))
            .ok_or(bad)?;
        let input = req["input"].as_str().ok_or(bad)?;
        let session: Vec<String> = req
            .get("session_permissions")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|_| bad)?
            .unwrap_or_default();
        let (saved, kv) = db.query_row(
            "SELECT settings,kv FROM plugin_data WHERE id=?1",
            [&m.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        let data = Invocation {
            settings: m.settings(&serde_json::from_str(&saved)?),
            kv: serde_json::from_str::<Kv>(&kv)?,
            grants: self.grants.clone(),
            session,
            ..Default::default()
        };
        Ok((data, index as i32, input))
    }
}
