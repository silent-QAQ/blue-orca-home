//! Session runtime state. Never store tool arguments, results or provider secrets here.
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;
const DB: &str = "运行记录读写失败";
type Reply = Result<Value, String>;
fn db(dir: &Path) -> Result<rusqlite::Connection, String> {
    super::open(dir).map_err(|e| e.to_string())
}
fn valid(v: &Value) -> bool {
    matches!(v["permission"].as_str(), Some("off" | "ask" | "full"))
        && v["thinking"].is_boolean()
        && v["auto_diary"].is_boolean()
        && matches!(v["context_tokens"].as_u64(), Some(1024..=2097152))
        && matches!(v["facts_max_lines"].as_u64(), Some(0..=1000))
        && matches!(v["recall_tokens"].as_u64(), Some(0..=4000))
}
pub fn settings(dir: &Path, req: &Value) -> Reply {
    let write = req["op"] == "save_settings";
    let mut conn = db(dir)?;
    let tx = conn
        .transaction_with_behavior(if write {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })
        .map_err(|_| DB)?;
    let row: Option<(String, i64)> = tx
        .query_row(
            "SELECT config,revision FROM runtime_options WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| DB)?;
    let (mut config, mut revision) = match row {
        Some((s, n)) => (serde_json::from_str::<Value>(&s).map_err(|_| DB)?, n),
        None => (
            json!({"permission":"ask","context_tokens":12000,"auto_diary":false,"thinking":false}),
            0,
        ),
    };
    // Supply missing fields for older profiles without changing their revision on read.
    let options = config.as_object_mut().ok_or(DB)?;
    options.entry("facts_max_lines").or_insert(json!(100));
    options.entry("recall_tokens").or_insert(json!(800));
    options.entry("runtime_mode").or_insert(json!("kernel"));
    if !valid(&config) {
        return Err("运行配置损坏，请检查备份".into());
    }
    if write {
        if let Some(v) = req.get("revision")
            && v.as_i64() != Some(revision)
        {
            return Err("设置已被修改，请刷新重试".into());
        }
        for k in [
            "permission",
            "context_tokens",
            "auto_diary",
            "thinking",
            "facts_max_lines",
            "recall_tokens",
            "runtime_mode",
        ] {
            if let Some(v) = req.get(k) {
                config[k] = v.clone();
            }
        }
        if !matches!(
            config["runtime_mode"].as_str(),
            Some("kernel" | "interaction")
        ) {
            return Err("运行模式无效".into());
        }
        if !valid(&config) {
            return Err("请检查工具权限、上下文（1024～2097152）、共享事实行数（0～1000）和召回预算（0～4000）".into());
        }
        revision = revision.checked_add(1).ok_or(DB)?;
        tx.execute("INSERT INTO runtime_options(id,config,revision) VALUES(1,?,?) ON CONFLICT(id) DO UPDATE SET config=excluded.config,revision=excluded.revision",params![config.to_string(),revision]).map_err(|_|DB)?;
    }
    tx.commit().map_err(|_| DB)?;
    config["revision"] = json!(revision);
    Ok(config)
}
pub fn interaction_context(dir: &Path, sid: &str) -> Reply {
    db(dir)?.query_row(
        "SELECT p.id,p.revision FROM sessions s JOIN personas p ON p.id=s.current_persona_id WHERE s.id=? AND s.deleted_at IS NULL",
        [sid],
        |r| Ok(json!({"persona_id":r.get::<_, String>(0)?,"persona_revision":r.get::<_, i64>(1)?})),
    ).map_err(|_| "会话不可用".into())
}

/// Reusable read-only observer for calls that may outlive their approval dialog.
/// Each statement sees the latest committed settings. Contention fails closed.
pub struct ToolGrant {
    connection: std::sync::Mutex<rusqlite::Connection>,
    session: String,
    persona: String,
    persona_revision: i64,
    revision: i64,
}
impl ToolGrant {
    pub fn open(
        dir: &Path,
        sid: &str,
        persona: &str,
        persona_revision: i64,
        revision: i64,
    ) -> Result<Self, String> {
        let conn = db(dir)?;
        conn.busy_timeout(std::time::Duration::ZERO)
            .map_err(|_| DB)?;
        conn.pragma_update(None, "query_only", true)
            .map_err(|_| DB)?;
        Ok(Self {
            connection: std::sync::Mutex::new(conn),
            session: sid.into(),
            persona: persona.into(),
            persona_revision,
            revision,
        })
    }
    pub fn current(&self) -> bool {
        self.connection.lock().is_ok_and(|db| {
            db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN personas p ON p.id=s.current_persona_id
             LEFT JOIN runtime_options r ON r.id=1 WHERE s.id=?1 AND s.deleted_at IS NULL
             AND p.id=?2 AND p.revision=?3 AND coalesce(r.revision,0)=?4
             AND (r.id IS NULL OR json_extract(r.config,'$.permission') IN ('ask','full')))",
            params![self.session,self.persona,self.persona_revision,self.revision],
            |r| r.get::<_, bool>(0)).unwrap_or(false)
        })
    }
}

pub fn ensure_new(dir: &Path, sid: &str, turn: &str) -> Result<(), String> {
    let used:bool=db(dir)?.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND turn_id=?2 UNION ALL SELECT 1 FROM tool_runs WHERE session_id=?1 AND turn_id=?2 UNION ALL SELECT 1 FROM fact_writes WHERE session_id=?1 AND turn_id=?2)",[sid,turn],|r|r.get(0)).map_err(|_|DB)?;
    if used {
        Err("该轮次已有消息或执行记录，不能重新执行".into())
    } else {
        Ok(())
    }
}
pub fn begin_tool(dir: &Path, sid: &str, turn: &str, id: &str, name: &str) -> Result<(), String> {
    let n=db(dir)?.execute("INSERT INTO tool_runs(session_id,turn_id,call_id,name) SELECT id,?2,?3,?4 FROM sessions WHERE id=?1 AND deleted_at IS NULL ON CONFLICT DO NOTHING",[sid,turn,id,name]).map_err(|_|DB)?;
    if n == 1 {
        Ok(())
    } else {
        Err("调用已处理或会话不可用".into())
    }
}
pub fn end_tool(dir: &Path, sid: &str, turn: &str, id: &str, ok: bool) -> Result<(), String> {
    let n=db(dir)?.execute("UPDATE tool_runs SET ok=? WHERE session_id=? AND turn_id=? AND call_id=? AND ok IS NULL",params![ok,sid,turn,id]).map_err(|_|DB)?;
    if n == 1 { Ok(()) } else { Err(DB.into()) }
}
pub fn history(dir: &Path, sid: &str) -> Reply {
    let conn = db(dir)?;
    let mut stmt=conn.prepare("SELECT t.name,t.ok,t.call_id,t.created_at,t.turn_id FROM tool_runs t JOIN sessions s ON s.id=t.session_id WHERE t.session_id=? AND s.deleted_at IS NULL ORDER BY t.rowid DESC LIMIT 100").map_err(|_|DB)?;
    let rows=stmt.query_map([sid],|r|Ok(json!({"name":r.get::<_,String>(0)?,"ok":r.get::<_,Option<bool>>(1)?,"call_id":r.get::<_,String>(2)?,"created_at":r.get::<_,String>(3)?,"turn_id":r.get::<_,String>(4)?}))).map_err(|_|DB)?;
    Ok(Value::Array(
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| DB)?,
    ))
}
// Channel session ids are namespaced by the adapter. A trashed session stays closed.
pub fn channel_session(dir: &Path, origin: &str) -> Result<String, String> {
    if !origin.starts_with("onebot:")
        || origin.len() > 128
        || !origin
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b':')
    {
        return Err("无效渠道来源".into());
    }
    let conn = db(dir)?;
    conn.execute("INSERT INTO sessions(id,title,current_persona_id,isolated) VALUES(?1,?1,'default',1) ON CONFLICT(id) DO NOTHING",[origin]).map_err(|_|DB)?;
    conn.query_row(
        "SELECT lower(hex(randomblob(16))) FROM sessions WHERE id=? AND deleted_at IS NULL",
        [origin],
        |r| r.get(0),
    )
    .map_err(|_| "渠道会话已停用".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_settings_and_tool_reservations_survive_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        crate::initialize(dir).unwrap();
        assert_eq!(settings(dir, &json!({})).unwrap()["permission"], "ask");
        let save = json!({"op":"save_settings","permission":"off","revision":0,"secret":"ignored"});
        let value = settings(dir, &save).unwrap();
        assert!(value.get("secret").is_none());
        assert!(settings(dir, &save).is_err());
        assert!(settings(dir, &json!({"op":"save_settings","permission":"unknown"})).is_err());
        assert_eq!(settings(dir, &json!({})).unwrap(), value);
        let sid = "onebot:1:private:2";
        let t = channel_session(dir, sid).unwrap();
        ensure_new(dir, sid, &t).unwrap();
        begin_tool(dir, sid, &t, "id", "recall_memory").unwrap();
        crate::initialize(dir).unwrap();
        assert!(ensure_new(dir, sid, &t).is_err());
        assert!(begin_tool(dir, sid, &t, "id", "recall_memory").is_err());
        end_tool(dir, sid, &t, "id", true).unwrap();
        assert_eq!(history(dir, sid).unwrap()[0]["ok"], true);
    }
}
