//! Host-owned durable plugin task state. Guest code never receives this API.
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};

const MAX_PAYLOAD: usize = 16 * 1024;
const MAX_RESULT: usize = 16 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPlan {
    pub event_id: String,
    pub due_at_ms: i64,
    pub payload: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskLease {
    pub plugin_id: String,
    pub task_id: String,
    pub event_id: String,
    pub due_at_ms: i64,
    pub payload: Value,
    pub package_sha256: String,
    pub plugin_revision: i64,
    pub token: i64,
    pub attempt: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResult {
    pub next: Option<TaskPlan>,
    pub result: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskOutput {
    version: u32,
    result: Value,
    next: Option<TaskPlan>,
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

pub(crate) fn lease_current(dir: &Path, lease: &TaskLease) -> bool {
    Connection::open_with_flags(
        dir.join("plugins.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()
    .and_then(|db| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM plugin_tasks t JOIN plugins p ON p.id=t.plugin_id
             JOIN plugin_data d ON d.id=t.plugin_id WHERE t.plugin_id=?1 AND t.task_id=?2
             AND t.state='running' AND t.lease_token=?3 AND p.status='enabled'
             AND p.sha256=?4 AND d.revision=?5)",
            params![
                lease.plugin_id,
                lease.task_id,
                lease.token,
                lease.package_sha256,
                lease.plugin_revision
            ],
            |r| r.get(0),
        )
        .ok()
    })
    .unwrap_or(false)
}

pub(crate) fn decode_output(text: &str) -> Result<TaskResult, String> {
    if text.len() > MAX_RESULT {
        return Err("插件任务结果超过 16 KiB".into());
    }
    let output: TaskOutput = serde_json::from_str(text).map_err(|_| "插件事件结果格式无效")?;
    if output.version != 1 {
        return Err("不支持的插件事件结果版本".into());
    }
    if let Some(next) = &output.next {
        validate_plan(next)?;
        let earliest = now_ms().saturating_add(1_000);
        let latest = now_ms().saturating_add(30 * 24 * 60 * 60 * 1_000);
        if next.due_at_ms < earliest || next.due_at_ms > latest {
            return Err("插件下次唤醒时间必须在 1 秒至 30 天内".into());
        }
    }
    Ok(TaskResult {
        next: output.next,
        result: output.result,
    })
}

fn valid_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

fn validate_plan(plan: &TaskPlan) -> Result<String, String> {
    if plan.event_id.is_empty()
        || plan.event_id.len() > 128
        || plan.event_id.chars().any(char::is_control)
        || plan.due_at_ms <= 0
    {
        return Err("插件任务计划格式无效".into());
    }
    let payload = serde_json::to_string(&plan.payload).map_err(|_| "插件任务输入无效")?;
    if payload.len() > MAX_PAYLOAD {
        return Err("插件任务输入超过 16 KiB".into());
    }
    Ok(payload)
}

fn open(dir: &Path) -> Result<Connection, String> {
    // The normal plugin command owns schema upgrades. Run it before using this
    // host-only API so a fresh profile and an upgraded profile share one path.
    crate::command(dir, &serde_json::json!({"op":"plugin_list"}))?;
    let db = Connection::open(dir.join("plugins.sqlite3")).map_err(|_| "插件数据库不可用")?;
    db.busy_timeout(Duration::from_millis(500))
        .map_err(|_| "插件数据库不可用")?;
    Ok(db)
}

/// Create or replace a named task after checking that its owning plugin is enabled.
pub fn schedule_task(
    dir: &Path,
    plugin_id: &str,
    task_id: &str,
    plan: TaskPlan,
) -> Result<(), String> {
    if !valid_id(plugin_id) || !valid_id(task_id) {
        return Err("插件任务标识无效".into());
    }
    let payload = validate_plan(&plan)?;
    let mut db = open(dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| "插件数据库正忙")?;
    let manifest: Option<String> = tx
        .query_row(
            "SELECT manifest FROM plugins WHERE id=?1 AND status='enabled'",
            [plugin_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| "插件数据库不可用")?;
    let manifest = manifest.ok_or("插件未安装或已停用，不能安排后台任务")?;
    let manifest = crate::package::Manifest::parse(&manifest).map_err(|_| "插件清单无效")?;
    if !manifest.tasks.iter().any(|task| task.name == task_id) {
        return Err("插件没有声明此后台任务".into());
    }
    tx.execute(
        "INSERT INTO plugin_tasks(plugin_id,task_id,event_id,due_at_ms,payload,state,
             lease_until_ms,lease_token,attempts,last_result,updated_at_ms)
         VALUES(?1,?2,?3,?4,?5,'scheduled',NULL,1,0,NULL,?6)
         ON CONFLICT(plugin_id,task_id) DO UPDATE SET event_id=excluded.event_id,
             due_at_ms=excluded.due_at_ms,payload=excluded.payload,state='scheduled',
             lease_until_ms=NULL,lease_token=plugin_tasks.lease_token+1,attempts=0,
             last_result=NULL,updated_at_ms=excluded.updated_at_ms",
        params![
            plugin_id,
            task_id,
            plan.event_id,
            plan.due_at_ms,
            payload,
            now_ms()
        ],
    )
    .map_err(|_| "无法保存插件任务")?;
    tx.commit().map_err(|_| "无法保存插件任务".into())
}

/// Atomically lease a bounded batch. Expired leases retry the same event ID.
pub fn claim_due_tasks(
    dir: &Path,
    now: i64,
    lease_ms: i64,
    limit: usize,
) -> Result<Vec<TaskLease>, String> {
    if now <= 0 || !(1_000..=300_000).contains(&lease_ms) || !(1..=32).contains(&limit) {
        return Err("插件任务领取参数无效".into());
    }
    let mut db = open(dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| "插件数据库正忙")?;
    let mut stmt = tx
        .prepare(
            "SELECT t.plugin_id,t.task_id,t.event_id,t.due_at_ms,t.payload,t.lease_token,
                    t.attempts,p.sha256,d.revision
             FROM plugin_tasks t JOIN plugins p ON p.id=t.plugin_id
             JOIN plugin_data d ON d.id=t.plugin_id
             WHERE p.status='enabled' AND (
                 (t.state='scheduled' AND t.due_at_ms<=?1) OR
                 (t.state='running' AND t.lease_until_ms<=?1))
             ORDER BY t.due_at_ms,t.plugin_id,t.task_id LIMIT ?2",
        )
        .map_err(|_| "插件任务表不可用")?;
    let rows = stmt
        .query_map(params![now, limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(|_| "插件任务不可用")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| "插件任务不可用")?;
    drop(stmt);
    let mut leases = Vec::with_capacity(rows.len());
    for (plugin_id, task_id, event_id, due_at_ms, payload, old_token, attempt, digest, revision) in
        rows
    {
        let token = old_token.saturating_add(1);
        tx.execute(
            "UPDATE plugin_tasks SET state='running',lease_until_ms=?1,lease_token=?2,
                 attempts=attempts+1,updated_at_ms=?3
             WHERE plugin_id=?4 AND task_id=?5 AND lease_token=?6",
            params![
                now.saturating_add(lease_ms),
                token,
                now,
                plugin_id,
                task_id,
                old_token
            ],
        )
        .map_err(|_| "插件任务领取失败")?;
        leases.push(TaskLease {
            plugin_id,
            task_id,
            event_id,
            due_at_ms,
            payload: serde_json::from_str(&payload).map_err(|_| "插件任务数据损坏")?,
            package_sha256: digest,
            plugin_revision: revision,
            token,
            attempt: attempt.saturating_add(1),
        });
    }
    tx.commit().map_err(|_| "插件任务领取失败")?;
    Ok(leases)
}

/// A stale worker cannot finish after replacement, disable, revoke or upgrade.
pub fn finish_task(dir: &Path, lease: &TaskLease, outcome: TaskResult) -> Result<(), String> {
    let result = serde_json::to_string(&outcome.result).map_err(|_| "插件任务结果无效")?;
    if result.len() > MAX_RESULT {
        return Err("插件任务结果超过 16 KiB".into());
    }
    let next_payload = outcome.next.as_ref().map(validate_plan).transpose()?;
    let mut db = open(dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| "插件数据库正忙")?;
    let current: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM plugin_tasks t JOIN plugins p ON p.id=t.plugin_id
             JOIN plugin_data d ON d.id=t.plugin_id WHERE t.plugin_id=?1 AND t.task_id=?2
             AND t.state='running' AND t.lease_token=?3 AND p.status='enabled'
             AND p.sha256=?4 AND d.revision=?5)",
            params![
                lease.plugin_id,
                lease.task_id,
                lease.token,
                lease.package_sha256,
                lease.plugin_revision
            ],
            |r| r.get(0),
        )
        .map_err(|_| "插件任务不可用")?;
    if !current {
        return Err("插件任务租约已失效，结果已丢弃".into());
    }
    if let (Some(next), Some(payload)) = (&outcome.next, next_payload) {
        tx.execute(
            "UPDATE plugin_tasks SET event_id=?1,due_at_ms=?2,payload=?3,state='scheduled',
                 lease_until_ms=NULL,attempts=0,last_result=?4,updated_at_ms=?5
             WHERE plugin_id=?6 AND task_id=?7 AND lease_token=?8",
            params![
                next.event_id,
                next.due_at_ms,
                payload,
                result,
                now_ms(),
                lease.plugin_id,
                lease.task_id,
                lease.token
            ],
        )
        .map_err(|_| "无法保存插件任务结果")?;
    } else {
        tx.execute(
            "UPDATE plugin_tasks SET state='completed',lease_until_ms=NULL,last_result=?1,
                 updated_at_ms=?2 WHERE plugin_id=?3 AND task_id=?4 AND lease_token=?5",
            params![
                result,
                now_ms(),
                lease.plugin_id,
                lease.task_id,
                lease.token
            ],
        )
        .map_err(|_| "无法保存插件任务结果")?;
    }
    tx.commit().map_err(|_| "无法保存插件任务结果".into())
}

pub fn cancel_task(dir: &Path, plugin_id: &str, task_id: &str) -> Result<bool, String> {
    if !valid_id(plugin_id) || !valid_id(task_id) {
        return Err("插件任务标识无效".into());
    }
    let db = open(dir)?;
    let changed = db
        .execute(
            "UPDATE plugin_tasks SET state='cancelled',lease_until_ms=NULL,
                 lease_token=lease_token+1,updated_at_ms=?1
             WHERE plugin_id=?2 AND task_id=?3 AND state IN ('scheduled','running')",
            params![now_ms(), plugin_id, task_id],
        )
        .map_err(|_| "无法取消插件任务")?;
    Ok(changed == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use serde_json::json;
    use sha2::Digest;
    use tempfile::tempdir;

    fn scenario() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn install(dir: &Path) {
        let mut package: Value =
            serde_json::from_str(include_str!("../examples/echo/package.json")).unwrap();
        let manifest = format!(
            "{}\n[[tasks]]\nname = \"watch\"\ntool = \"echo\"\n",
            package["manifest"].as_str().unwrap()
        );
        let wasm = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            package["wasm_base64"].as_str().unwrap(),
        )
        .unwrap();
        let digest = sha2::Sha256::new()
            .chain_update(manifest.as_bytes())
            .chain_update([0])
            .chain_update(&wasm)
            .finalize();
        package["manifest"] = Value::String(manifest.clone());
        package["size"] = json!(manifest.len() + 1 + wasm.len());
        package["sha256"] = Value::String(format!("{digest:x}"));
        crate::command(dir, &package).unwrap();
    }

    fn install_event_fixture(dir: &Path) {
        let mut package: Value =
            serde_json::from_str(include_str!("../examples/echo/package.json")).unwrap();
        let manifest = format!(
            "{}\n[[tasks]]\nname = \"watch\"\ntool = \"echo\"\n",
            package["manifest"].as_str().unwrap()
        );
        let output = r#"{"version":1,"result":{"ok":true},"next":null}"#;
        let wat = format!(
            "(module (memory (export \"memory\") 1) (data (i32.const 0) \"{}\") (func (export \"run\") (param i32 i32) (result i32) i32.const {}))",
            output.replace('"', "\\22"),
            output.len()
        );
        let wasm = wat::parse_str(wat).unwrap();
        let digest = sha2::Sha256::new()
            .chain_update(manifest.as_bytes())
            .chain_update([0])
            .chain_update(&wasm)
            .finalize();
        package["manifest"] = Value::String(manifest.clone());
        package["wasm_base64"] =
            Value::String(base64::engine::general_purpose::STANDARD.encode(&wasm));
        package["size"] = json!(manifest.len() + 1 + wasm.len());
        package["sha256"] = Value::String(format!("{digest:x}"));
        crate::command(dir, &package).unwrap();
    }

    fn plan(id: &str, due_at_ms: i64) -> TaskPlan {
        TaskPlan {
            event_id: id.into(),
            due_at_ms,
            payload: json!({"kind":"tick","n":1}),
        }
    }

    #[test]
    fn tasks_are_due_once_and_expired_leases_retry_with_the_same_event_id() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        assert!(
            claim_due_tasks(dir.path(), 99, 1_000, 8)
                .unwrap()
                .is_empty()
        );
        let first = claim_due_tasks(dir.path(), 100, 1_000, 8).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].event_id, "event-1");
        assert!(
            claim_due_tasks(dir.path(), 200, 1_000, 8)
                .unwrap()
                .is_empty()
        );
        let retry = claim_due_tasks(dir.path(), 1_100, 1_000, 8).unwrap();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].event_id, "event-1");
        assert!(retry[0].token > first[0].token);
        assert!(
            finish_task(
                dir.path(),
                &first[0],
                TaskResult {
                    next: None,
                    result: json!({"stale":true})
                }
            )
            .unwrap_err()
            .contains("租约")
        );
    }

    #[test]
    fn completion_reschedules_atomically_and_cancel_invalidates_worker() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        let lease = claim_due_tasks(dir.path(), 100, 1_000, 1)
            .unwrap()
            .remove(0);
        finish_task(
            dir.path(),
            &lease,
            TaskResult {
                next: Some(plan("event-2", 500)),
                result: json!({"checked":true}),
            },
        )
        .unwrap();
        assert!(
            claim_due_tasks(dir.path(), 499, 1_000, 1)
                .unwrap()
                .is_empty()
        );
        let next = claim_due_tasks(dir.path(), 500, 1_000, 1)
            .unwrap()
            .remove(0);
        assert_eq!(next.event_id, "event-2");
        assert!(cancel_task(dir.path(), "demo.echo", "watch").unwrap());
        assert!(
            finish_task(
                dir.path(),
                &next,
                TaskResult {
                    next: None,
                    result: json!({"sent":true})
                }
            )
            .unwrap_err()
            .contains("租约")
        );
        assert!(
            claim_due_tasks(dir.path(), 10_000, 1_000, 1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn duplicate_event_ids_are_rejected_and_disable_cancels_pending_work() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        assert!(schedule_task(dir.path(), "demo.echo", "other", plan("event-1", 100)).is_err());
        crate::command(
            dir.path(),
            &serde_json::json!({"op":"plugin_disable","id":"demo.echo"}),
        )
        .unwrap();
        assert!(
            claim_due_tasks(dir.path(), 100, 1_000, 1)
                .unwrap()
                .is_empty()
        );
        assert!(schedule_task(dir.path(), "demo.echo", "other", plan("event-2", 100)).is_err());
    }

    #[test]
    fn plugin_list_exposes_task_status_and_ui_can_cancel_by_digest() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        let catalog = crate::command(dir.path(), &serde_json::json!({"op":"plugin_list"})).unwrap();
        let plugin = &catalog["plugins"][0];
        assert_eq!(plugin["tasks"][0]["id"], "watch");
        assert_eq!(plugin["tasks"][0]["state"], "scheduled");
        let cancelled = crate::command(
            dir.path(),
            &serde_json::json!({
                "op":"plugin_task_cancel",
                "id":"demo.echo",
                "task_id":"watch",
                "expected_sha256":plugin["sha256"]
            }),
        )
        .unwrap();
        assert_eq!(cancelled["cancelled"], true);
        let catalog = crate::command(dir.path(), &serde_json::json!({"op":"plugin_list"})).unwrap();
        assert_eq!(catalog["plugins"][0]["tasks"][0]["state"], "cancelled");
    }

    #[test]
    fn completed_event_id_can_be_reused_by_a_later_cycle() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        let lease = claim_due_tasks(dir.path(), 100, 1_000, 1)
            .unwrap()
            .remove(0);
        finish_task(
            dir.path(),
            &lease,
            TaskResult {
                next: None,
                result: json!({"done":true}),
            },
        )
        .unwrap();
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 200)).unwrap();
        assert_eq!(claim_due_tasks(dir.path(), 200, 1_000, 1).unwrap().len(), 1);
    }

    #[test]
    fn event_output_requires_known_version_and_bounded_next_wakeup() {
        let valid = serde_json::json!({
            "version":1,
            "result":{"changed":false},
            "next":{"event_id":"poll-2","due_at_ms":now_ms()+60_000,"payload":{"cursor":"x"}}
        });
        assert!(decode_output(&valid.to_string()).is_ok());
        let unknown = serde_json::json!({"version":2,"result":null,"next":null});
        assert!(
            decode_output(&unknown.to_string())
                .unwrap_err()
                .contains("版本")
        );
        let overdue = serde_json::json!({
            "version":1,"result":null,
            "next":{"event_id":"poll-2","due_at_ms":now_ms(),"payload":{}}
        });
        assert!(
            decode_output(&overdue.to_string())
                .unwrap_err()
                .contains("唤醒时间")
        );
        let extra = serde_json::json!({"version":1,"result":null,"next":null,"send":"now"});
        assert!(decode_output(&extra.to_string()).is_err());
    }

    #[test]
    fn leased_task_runs_declared_tool_and_persists_versioned_result() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install_event_fixture(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        let lease = claim_due_tasks(dir.path(), 100, 1_000, 1)
            .unwrap()
            .remove(0);
        let outcome = crate::run_task(dir.path(), &lease).unwrap();
        assert_eq!(outcome.result, json!({"ok":true}));
        assert!(outcome.next.is_none());
        assert!(
            claim_due_tasks(dir.path(), 10_000, 1_000, 1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn concurrent_workers_cannot_claim_the_same_due_task() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        schedule_task(dir.path(), "demo.echo", "watch", plan("event-1", 100)).unwrap();
        let path = dir.path().to_owned();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    claim_due_tasks(&path, 100, 1_000, 1).unwrap().len()
                })
            })
            .collect();
        barrier.wait();
        let claimed: usize = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum();
        assert_eq!(claimed, 1);
    }

    #[test]
    fn existing_plugin_database_migrates_to_task_schema() {
        let _scenario = scenario();
        let dir = tempdir().unwrap();
        install(dir.path());
        let db = Connection::open(dir.path().join("plugins.sqlite3")).unwrap();
        db.execute_batch("DROP TABLE plugin_tasks; PRAGMA user_version=2;")
            .unwrap();
        drop(db);
        assert!(
            claim_due_tasks(dir.path(), 100, 1_000, 1)
                .unwrap()
                .is_empty()
        );
        let db = Connection::open(dir.path().join("plugins.sqlite3")).unwrap();
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4);
    }
}
