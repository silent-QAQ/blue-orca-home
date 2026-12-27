//! JSON command boundary shared by native and desktop clients. Call on a blocking worker.
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) mod compatibility;
pub mod delivery;
mod facts;
pub(crate) mod memory;
pub use memory::group_topic;
mod community;
mod plans;
pub use community::{PublishOutcome, publish_confirmed};
pub mod stickers;
pub use community::draft_preview;
mod retrieval;
#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("{0}")]
    Input(&'static str),
    #[error("本地对话数据读写失败，请检查存储空间或稍后重试")]
    Storage(#[from] rusqlite::Error),
    #[error(transparent)]
    Open(#[from] crate::Error),
}
use Failure::Input;
type ChatResult<T> = Result<T, Failure>;
const INVALID: Failure = Input("参数缺失或格式不正确");
const UNAVAILABLE: Failure = Input("会话不存在或已移入回收站");

pub fn command(dir: &Path, req: &Value) -> Result<Value, String> {
    run(dir, req).map_err(|e| e.to_string())
}

fn run(dir: &Path, req: &Value) -> ChatResult<Value> {
    let op = req["op"].as_str().ok_or(INVALID)?;
    let mut db = super::open(dir)?;
    let behavior = match op {
        "history" | "facts" | "fact_history" => TransactionBehavior::Deferred,
        _ => TransactionBehavior::Immediate,
    };
    let tx = db.transaction_with_behavior(behavior)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != super::MIGRATIONS.len() as i64 {
        return Err(Input("数据库版本不匹配，请重新启动或升级应用"));
    }
    let result = match op {
        "snapshot" => snapshot(&tx)?,
        "create_community_draft" | "community_drafts" | "change_community_draft" => {
            community::command(dir, &tx, req, op)?
        }
        "get_people" | "save_people" => memory::settings(&tx, req)?,
        "memory_tick" => memory::maintain(&tx, None)?,
        "daily_memories" => memory::list(&tx, &Session::load(&tx, token(req, "session_id")?)?)?,
        "model_compatibility" => compatibility::command(&tx, req)?,
        "model_profile" => compatibility::profile_command(&tx, req)?,
        "put_model" | "bind" | "delete_model" => model(&tx, req, op)?,
        "put_persona" => put_persona(&tx, req)?,
        "put_session" => put_session(&tx, req)?,
        "save_design" => save_design(&tx, req)?,
        "claim_plan" | "finish_plan" | "plan_active" | "add_plan" | "change_plan" | "plans"
        | "has_plans" | "clear_notes" | "save_note" | "study_sharing" => {
            plans::command(&tx, req, op)?
        }
        "trash" | "restore" => move_session(&tx, req, op == "trash")?,
        "history" | "commit" | "context" | "facts" | "put_fact" | "delete_fact"
        | "fact_history" | "search" | "pin" | "edit_facts" | "recall_memory"
        | "inspect_execution" => {
            let session = Session::load(&tx, token(req, "session_id")?)?;
            match op {
                "history" => Value::Array(history(&tx, &session, req, false)?),
                "commit" => {
                    if req["scheduled"] == true {
                        plans::command(&tx, req, "plan_active")?;
                    }
                    commit(&tx, &session, req)?
                }
                "context" => context(&tx, &session, req)?,
                "recall_memory" | "inspect_execution" => {
                    check_tool_access(&tx, &session, req)?;
                    if op == "recall_memory" {
                        retrieval::recall_tool(&tx, &session, req)?
                    } else {
                        inspect_execution(&tx, &session, req)?
                    }
                }
                "search" => retrieval::search(&tx, &session, req, false)?,
                "pin" => retrieval::pin(&tx, &session, req)?,
                _ => facts::command(&tx, &session, req, op)?,
            }
        }
        _ => return Err(Input("不支持的对话操作")),
    };
    tx.commit()?;
    Ok(result)
}

fn text<'a>(req: &'a Value, field: &str, max: usize) -> ChatResult<&'a str> {
    req[field]
        .as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= max && !v.contains('\0'))
        .ok_or(INVALID)
}

fn label<'a>(req: &'a Value, field: &str, max: usize) -> ChatResult<&'a str> {
    let value = text(req, field, max * 4)?.trim();
    if value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(INVALID);
    }
    Ok(value)
}

fn token<'a>(req: &'a Value, field: &str) -> ChatResult<&'a str> {
    let value = text(req, field, 256)?;
    if value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(INVALID);
    }
    Ok(value)
}

fn number(req: &Value, field: &str, default: i64, min: i64, max: i64) -> ChatResult<i64> {
    if req[field].is_null() {
        return Ok(default);
    }
    req[field]
        .as_i64()
        .filter(|n| (min..=max).contains(n))
        .ok_or(INVALID)
}

fn new_id(db: &Connection) -> rusqlite::Result<String> {
    db.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
}

fn string(row: &Row<'_>, col: usize) -> rusqlite::Result<String> {
    row.get(col)
}

fn rows(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<Value>,
) -> rusqlite::Result<Vec<Value>> {
    db.prepare(sql)?.query_map(args, map)?.collect()
}

fn snapshot(db: &Connection) -> ChatResult<Value> {
    // Never recreate a trashed conversation. A new session has its own identity.
    db.execute(
        "INSERT INTO sessions(id,title,current_persona_id)
                SELECT lower(hex(randomblob(16))),'新对话','default'
                WHERE NOT EXISTS(SELECT 1 FROM sessions WHERE deleted_at IS NULL AND id NOT GLOB 'agent:*' AND id NOT GLOB 'design:*')",
        [],
    )?;
    let models = compatibility::models(db)?;
    let mut bindings = json!({});
    let mut routes = json!({});
    let mut configured = json!({});
    let mut stmt = db.prepare(
        "SELECT b.role,b.model_id,p.enabled FROM model_bindings b JOIN models m ON b.model_id=m.id
        JOIN providers p ON p.id=m.provider_id ORDER BY b.role,b.priority",
    )?;
    let mut bound = stmt.query([])?;
    while let Some(row) = bound.next()? {
        let purpose = string(row, 0)?;
        configured[&purpose] = json!(true);
        if !row.get::<_, bool>(2)? {
            continue;
        }
        let id = string(row, 1)?;
        if bindings[&purpose].is_null() {
            bindings[&purpose] = json!(id);
            routes[&purpose] = json!([]);
        }
        routes[&purpose]
            .as_array_mut()
            .ok_or(INVALID)?
            .push(json!(id));
    }
    let personas = rows(
        db,
        "SELECT id,name,prompt,revision FROM personas ORDER BY rowid",
        [],
        |r| {
            Ok(
                json!({"id":string(r,0)?,"name":string(r,1)?,"prompt":string(r,2)?,"revision":r.get::<_,i64>(3)?}),
            )
        },
    )?;
    let mut sessions = rows(
        db,
        "SELECT id,title,current_persona_id,isolated FROM sessions
        WHERE deleted_at IS NULL ORDER BY updated_at DESC,rowid DESC",
        [],
        |r| {
            Ok(
                json!({"id":string(r,0)?,"title":string(r,1)?,"persona_id":string(r,2)?,"isolated":r.get::<_,bool>(3)?}),
            )
        },
    )?;
    // Session IDs are minted here and survive renames, backups and restores.
    let mut agents = Vec::new();
    let mut designs = Vec::new();
    sessions.retain(|row| {
        let id = row["id"].as_str().unwrap_or_default();
        if id.starts_with("agent:") {
            agents.push(row.clone());
        } else if id.starts_with("design:") {
            designs.push(row.clone());
        } else {
            return true;
        }
        false
    });
    let trash = rows(
        db,
        "SELECT id,title FROM sessions WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC,rowid DESC",
        [],
        |r| Ok(json!({"id":string(r,0)?,"title":string(r,1)?})),
    )?;
    Ok(
        json!({"models":models,"bindings":bindings,"routes":routes,"configured":configured,"personas":personas,"sessions":sessions,"agents":agents,"designs":designs,"trash":trash}),
    )
}

fn model(db: &Connection, req: &Value, op: &str) -> ChatResult<Value> {
    let disabled = Input("连接或模型不存在，或连接已禁用");
    if op == "put_model" {
        let provider = token(req, "provider_id")?;
        let name = label(req, "name", 256)?;
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id=? AND enabled=1)",
            [provider],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(disabled);
        }
        db.execute(
            "INSERT INTO models(id,provider_id,name) VALUES(lower(hex(randomblob(16))),?,?)
            ON CONFLICT(provider_id,name) DO NOTHING",
            [provider, name],
        )?;
        let id: String = db.query_row(
            "SELECT id FROM models WHERE provider_id=? AND name=?",
            [provider, name],
            |r| r.get(0),
        )?;
        return Ok(json!({"id":id}));
    }
    if op == "delete_model" {
        let id = token(req, "id")?;
        if db.execute("DELETE FROM models WHERE id=?", [id])? == 0 {
            return Err(Input("模型已被删除"));
        }
        db.execute("DELETE FROM app_settings WHERE key IN ('model_compatibility:' || ?, 'model_profile:' || ?)", params![id, id])?;
    } else {
        let purpose = token(req, "purpose")?;
        if !matches!(
            purpose,
            "chat"
                | "embedding"
                | "rerank"
                | "image"
                | "stt"
                | "tts"
                | "custom"
                | "vision"
                | "search"
                | "diary"
        ) {
            return Err(Input("未知模型用途"));
        }
        let ids = match (req.get("model_ids"), req.get("model_id")) {
            (Some(Value::Array(ids)), None) if ids.len() <= 32 => ids
                .iter()
                .map(|id| id.as_str().ok_or(INVALID))
                .collect::<ChatResult<Vec<_>>>()?,
            (None, Some(_)) => vec![token(req, "model_id")?],
            _ => return Err(Input("每个场景最多选择 32 个模型")),
        };
        db.execute("DELETE FROM model_bindings WHERE role=?", [purpose])?;
        for (priority, id) in ids.iter().enumerate() {
            if ids[..priority].contains(id) {
                return Err(Input("同一场景不可重复选择模型"));
            }
            if db.execute("INSERT INTO model_bindings(role,model_id,priority)
                SELECT ?,m.id,? FROM models m JOIN providers p ON p.id=m.provider_id WHERE m.id=? AND p.enabled=1",
                params![purpose,priority,id])? == 0 { return Err(disabled); }
        }
    }
    Ok(json!({"ok":true}))
}

fn put_persona(db: &Connection, req: &Value) -> ChatResult<Value> {
    let name = label(req, "name", 80)?;
    let prompt = text(req, "prompt", 65_536)?;
    let id = if req["id"].is_null() {
        let id = new_id(db)?;
        db.execute(
            "INSERT INTO personas(id,name,prompt) VALUES(?,?,?)",
            [id.as_str(), name, prompt],
        )?;
        id
    } else {
        let id = token(req, "id")?;
        if db.execute(
            "UPDATE personas SET name=?,prompt=?,revision=revision+1 WHERE id=?",
            [name, prompt, id],
        )? == 0
        {
            return Err(Input("人格不存在"));
        }
        id.to_owned()
    };
    Ok(json!({"id":id}))
}

// A design is one standalone exchange. The session and both messages commit together;
// failed or cancelled requests never leave empty sessions or technical prompts behind.
fn save_design(db: &Connection, req: &Value) -> ChatResult<Value> {
    let avatar = token(req, "avatar_id")?;
    if avatar.len() > 48
        || !avatar
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(INVALID);
    }
    let id = format!("design:{avatar}:{}", new_id(db)?);
    let title = label(req, "title", 160)?;
    db.execute(
        "INSERT INTO sessions(id,title,current_persona_id,isolated) VALUES(?,?,'default',1)",
        params![id, title],
    )?;
    let session = Session::load(db, &id)?;
    commit(db, &session, req)?;
    Ok(json!({"session_id":id}))
}

fn put_session(db: &Connection, req: &Value) -> ChatResult<Value> {
    let title = label(req, "title", 160)?;
    let persona = token(req, "persona_id")?;
    let isolated = req["isolated"].as_bool().ok_or(INVALID)?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM personas WHERE id=?)",
        [persona],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Input("人格不存在"));
    }
    let id = if req["id"].is_null() {
        let id = match req.get("kind").and_then(Value::as_str) {
            Some("agent") => format!("agent:{}", new_id(db)?),
            None | Some("chat") => new_id(db)?,
            _ => return Err(INVALID),
        };
        db.execute(
            "INSERT INTO sessions(title,current_persona_id,isolated,id) VALUES(?,?,?,?)",
            params![title, persona, isolated, id],
        )?;
        id
    } else {
        let id = token(req, "id")?;
        if id.starts_with("design:") {
            return Err(Input("请在角色外观中管理设计记录"));
        }
        if db.execute("UPDATE sessions SET title=?,current_persona_id=?,isolated=?,updated_at=CURRENT_TIMESTAMP
            WHERE id=? AND deleted_at IS NULL",params![title,persona,isolated,id])? == 0 {
            return Err(UNAVAILABLE);
        }
        id.to_owned()
    };
    Ok(json!({"id":id}))
}

fn move_session(db: &Connection, req: &Value, trash: bool) -> ChatResult<Value> {
    let id = token(req, "session_id")?;
    if db.execute("UPDATE sessions SET deleted_at=CASE WHEN ?1 THEN CURRENT_TIMESTAMP END,updated_at=CURRENT_TIMESTAMP
        WHERE id=?2 AND (deleted_at IS NULL)=?1",params![trash,id])? == 0 {
        return Err(Input("会话状态已变更，请刷新"));
    }
    Ok(json!({"ok":true}))
}

struct Session<'a> {
    id: &'a str,
    persona: String,
    name: String,
    revision: i64,
    prompt: String,
    isolated: bool,
}

impl<'a> Session<'a> {
    fn load(db: &Connection, id: &'a str) -> ChatResult<Self> {
        db.query_row(
            "SELECT p.id,p.name,p.revision,p.prompt,s.isolated FROM sessions s
            JOIN personas p ON p.id=s.current_persona_id WHERE s.id=? AND s.deleted_at IS NULL",
            [id],
            |r| {
                Ok(Self {
                    id,
                    persona: r.get(0)?,
                    name: r.get(1)?,
                    revision: r.get(2)?,
                    prompt: r.get(3)?,
                    isolated: r.get(4)?,
                })
            },
        )
        .optional()?
        .ok_or(UNAVAILABLE)
    }
    fn filter(&self) -> Option<&str> {
        self.isolated.then_some(self.persona.as_str())
    }
}

// A channel user row reserves its adjacent assistant slot even if the reply
// is confirmed after another turn. Gaps are intentional on permanent failure.
fn next_seq(db: &Connection, sid: &str) -> ChatResult<i64> {
    let (last, reserved) = db
        .query_row(
            "SELECT seq,role='user' AND delivery_id IS NOT NULL
        FROM messages WHERE session_id=? ORDER BY seq DESC LIMIT 1",
            [sid],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    last.checked_add(if reserved { 2 } else { 1 })
        .ok_or(Input("会话已满，请新建会话"))
}

fn commit(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    let turn = token(req, "turn_id")?;
    let user = text(req, "user", 262_144)?;
    let assistant = text(req, "assistant", 1_048_576)?;
    let reasoning = req["reasoning"]
        .as_str()
        .filter(|v| v.len() <= 1_048_576 && !v.contains('\0'))
        .ok_or(INVALID)?;
    if s.persona != token(req, "persona_id")?
        || number(req, "persona_revision", s.revision, 1, i64::MAX)? != s.revision
    {
        return Err(Input("人格已变更，请重新发送"));
    }
    let mut stmt = db.prepare(
        "SELECT role,text,reasoning,persona_id,seq FROM messages
        WHERE type='message' AND session_id=? AND turn_id=? ORDER BY seq",
    )?;
    let mut existing = stmt.query([s.id, turn])?;
    let pair = [("user", user, ""), ("assistant", assistant, reasoning)];
    let mut saved = None;
    for (role, body, thought) in pair {
        if let Some(row) = existing.next()? {
            if string(row, 0)? != role
                || string(row, 1)? != body
                || string(row, 2)? != thought
                || string(row, 3)? != s.persona
            {
                return Err(Input("轮次标识已占用，消息内容不一致"));
            }
            saved = Some(row.get::<_, i64>(4)?);
        } else if saved.is_some() {
            return Err(Input("已有轮次记录不完整，请检查数据"));
        } else {
            break;
        }
    }
    if let Some(seq) = saved {
        return Ok(json!({"duplicate":true,"seq":seq}));
    }
    if !memory::archive_sender(db, s.id, req["sender_qq"].as_str())? {
        return Ok(json!({"transient":true}));
    }
    let mut seq = next_seq(db, s.id)? - 1;
    for (role, body, thought) in pair {
        seq = seq.checked_add(1).ok_or(Input("会话已满，请新建会话"))?;
        let has_image = role == "user" && req["has_image"] == true;
        let description = if has_image && memory::local_image_memory(db, s.id)? {
            req["image_description"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains('\0') && s.chars().count() <= 600)
        } else {
            None
        };
        db.execute("INSERT INTO messages(id,session_id,seq,type,role,text,reasoning,persona_id,persona_name,persona_revision,turn_id,sender,has_image,image_description)
            VALUES(lower(hex(randomblob(16))),?,?,'message',?,?,?,?,?,?,?,?,?,?)",
            params![s.id,seq,role,body,thought,s.persona,s.name,s.revision,turn,req["sender_qq"].as_str(),has_image,description])?;
    }
    retrieval::index_pending(db, s.id)?;
    memory::maintain(db, Some(s.id))?;
    db.execute(
        "UPDATE sessions SET updated_at=CURRENT_TIMESTAMP WHERE id=?",
        [s.id],
    )?;
    Ok(json!({"duplicate":false,"seq":seq}))
}

fn history(
    db: &Connection,
    s: &Session<'_>,
    req: &Value,
    for_context: bool,
) -> ChatResult<Vec<Value>> {
    let before = number(req, "before", i64::MAX, 0, i64::MAX)?;
    let limit = if for_context {
        number(req, "limit", 32, 1, 32768)?
    } else {
        number(req, "limit", 50, 1, 100)?
    };
    let who = if for_context && s.id.starts_with("onebot:") {
        req["sender_qq"]
            .as_str()
            .or_else(|| s.id.split_once(":private:").map(|(_, id)| id))
    } else {
        None
    };
    let mut stmt = db.prepare("SELECT seq,role,text,id,ts,persona_id,persona_name,reasoning,pinned,turn_id,unixepoch(ts) FROM messages m
        WHERE session_id=?1 AND (?2 IS NULL OR persona_id=?2) AND seq<?3 AND type='message'
        AND role IN ('user','assistant') AND text IS NOT NULL AND excluded=0 AND transient=0
        AND (?6=0 OR (memory_origin IN ('native','app') AND (?8 IS NULL OR turn_id IS NOT ?8)))
        AND (?5 IS NULL OR sender=?5 OR (sender IS NULL AND session_id LIKE 'onebot:%:private:' || ?5))
        AND (?6=0 OR pinned=1 OR EXISTS(SELECT 1 FROM messages paired WHERE paired.session_id=m.session_id
            AND paired.turn_id=m.turn_id AND paired.type='message' AND paired.pinned=1) OR NOT EXISTS(SELECT 1 FROM daily_memory d WHERE d.session_id=m.session_id
            AND d.persona=m.persona_id AND d.person=?7 AND d.day=date(m.ts,'localtime') AND d.compressed=1))
        ORDER BY seq DESC LIMIT ?4")?;
    let mut cursor = stmt.query(params![
        s.id,
        s.filter(),
        before,
        limit,
        who,
        for_context,
        who.unwrap_or("app"),
        req["current_turn"].as_str()
    ])?;
    let mut result = Vec::new();
    let mut remaining = if for_context {
        (req["total_tokens"].as_u64().unwrap_or(12000).min(2097152) as usize * 4).max(1_048_576)
    } else {
        4_194_304usize
    };
    while let Some(row) = cursor.next()? {
        let seq: i64 = row.get(0)?;
        let role = string(row, 1)?;
        let body = string(row, 2)?;
        let reasoning = if for_context {
            String::new()
        } else {
            string(row, 7)?
        };
        let size = body.len() + reasoning.len();
        if !result.is_empty() && size > remaining {
            break;
        }
        remaining = remaining.saturating_sub(size);
        result.push(if for_context {
            json!({"seq":seq,"role":role,"content":body,"sent_at":row.get::<_,Option<i64>>(10)?,
                "turn_id":row.get::<_,Option<String>>(9)?})
        } else {
            json!({"seq":seq,"role":role,"text":body,"id":string(row,3)?,"ts":string(row,4)?,
                "persona_id":row.get::<_,Option<String>>(5)?,"persona_name":row.get::<_,Option<String>>(6)?,
                "reasoning":reasoning,"pinned":row.get::<_,bool>(8)?,"turn_id":row.get::<_,Option<String>>(9)?})
        });
    }
    result.reverse();
    Ok(result)
}

fn check_tool_access(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<()> {
    let revision = req["grant_revision"].as_i64().ok_or(INVALID)?;
    let (current, mode): (i64, String) = db.query_row(
        "SELECT coalesce((SELECT revision FROM runtime_options WHERE id=1),0),
                coalesce((SELECT json_extract(config,'$.permission') FROM runtime_options WHERE id=1),'ask')",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if s.id.starts_with("onebot:")
        || current != revision
        || !matches!(mode.as_str(), "ask" | "full")
        || req["persona_id"] != s.persona
        || req["persona_revision"] != s.revision
    {
        return Err(Input("授权或人格已变更，操作已取消"));
    }
    Ok(())
}

fn inspect_execution(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    let call = req["call_id"].as_str();
    let turn = token(req, "turn_id")?;
    // A call ID is unique only within a turn. For earlier turns require a
    // committed, visible message, so archived personas cannot leak activity.
    let items = rows(
        db,
        "SELECT t.name,t.ok,t.created_at FROM tool_runs t
        WHERE t.session_id=?1 AND t.ok IS NOT NULL AND t.name<>'inspect_execution'
        AND (?2 IS NULL OR (t.call_id=?2 AND t.turn_id=?3))
        AND (t.turn_id=?3 OR EXISTS(SELECT 1 FROM messages m WHERE m.session_id=t.session_id
             AND m.turn_id=t.turn_id AND m.type='message' AND m.transient=0 AND m.excluded=0
             AND (?4 IS NULL OR m.persona_id=?4))) ORDER BY t.rowid DESC LIMIT 10",
        params![s.id, call, turn, s.filter()],
        |r| Ok(json!({"name":string(r,0)?,"ok":r.get::<_,bool>(1)?,"created_at":string(r,2)?})),
    )?;
    Ok(json!({"ok":true,"executions":items}))
}

fn context(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    let identity = memory::context(db, s, req)?;
    let history = if s.id.starts_with("onebot:") && identity["person"].is_null() {
        Vec::new()
    } else {
        history(db, s, req, true)?
    };
    let external = req["external"] == true || s.id.starts_with("onebot:");
    let facts = if external {
        Vec::new()
    } else {
        facts::for_context(db, s, req)?
    };
    let fact_versions = if external {
        json!([])
    } else {
        facts::versions(db, s)?
    };
    let explicit = retrieval::explicit(req);
    let recall = if external
        && (!explicit
            || identity["person"].is_null()
            || req["sender_qq"].as_str().is_none()
            || !s.id.starts_with("onebot:"))
    {
        json!([])
    } else {
        retrieval::search(db, s, req, true)?
    };
    let study_notes = if external {
        Vec::new()
    } else {
        retrieval::study_notes(db, s, req, false)?
    };
    let diaries = if external {
        json!([])
    } else {
        super::diary::context_rows(db, s.id, &s.persona).map_err(|_| Input("日记读取失败"))?
    };
    Ok(
        json!({"persona_id":s.persona,"persona_revision":s.revision,"prompt":s.prompt,
        "identity":identity,"explicit":explicit,"recall_budget":req["recall_tokens"],"history":history,"facts":facts,"fact_versions":fact_versions,"recall":recall,"diaries":diaries,"study_notes":study_notes}),
    )
}
