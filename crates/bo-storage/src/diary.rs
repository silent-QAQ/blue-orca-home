//! Diary generation spans two transactions. No database handle survives the model call.
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

const DAILY: i64 = 20_000;
const MAX_SOURCE: i64 = 8_192;
const MAX_PAIRS: usize = 64;
// Unknown remote usage is charged conservatively, including prompt and reply allowance.
const OVERHEAD: i64 = 640;

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    // Only raised before writing a diary. Persist the pause despite returning an error.
    #[error("{0}")]
    Pause(&'static str),
    #[error("日记数据读写失败，请检查存储空间或稍后重试")]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Open(#[from] crate::Error),
}
use Error::{Invalid, Pause};
type DiaryResult<T> = Result<T, Error>;
const BAD: Error = Invalid("日记参数缺失或格式不正确");
const STALE: Error = Pause("日记来源已变更，请重新整理");

pub fn command(dir: &Path, req: &Value) -> Result<Value, String> {
    run(dir, req).map_err(|err| err.to_string())
}

fn field<'a>(v: &'a Value, key: &str) -> DiaryResult<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\0'))
        .ok_or(BAD)
}

struct Scope<'a> {
    session: &'a str,
    persona: &'a str,
    key: String,
}

fn run(dir: &Path, req: &Value) -> DiaryResult<Value> {
    let session = field(req, "session_id")?;
    let op = field(req, "op")?;
    let mut db = super::open(dir)?;
    let tx = db.transaction_with_behavior(if op == "diaries" {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
        != super::MIGRATIONS.len() as i64
    {
        return Err(Invalid("数据库版本不匹配，请重新启动或升级应用"));
    }
    let active: String = tx
        .query_row(
            "SELECT current_persona_id FROM sessions WHERE id=? AND deleted_at IS NULL",
            [session],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Invalid("会话不存在或已移入回收站"))?;
    let persona = if matches!(op, "diary_finish" | "diary_failed") {
        field(req, "persona_id")?
    } else {
        active.as_str()
    };
    let scope = Scope {
        session,
        persona,
        key: format!("diary_pending:{}:{session}{persona}", session.len()),
    };
    let result = match op {
        "diaries" => list(&tx, &scope),
        "diary_prepare" => prepare(&tx, &scope, req),
        "diary_finish" if active != persona => Err(Pause("当前人格已切换，请重新整理")),
        "diary_finish" => finish(&tx, &scope, req),
        "diary_failed" | "diary_resume" => {
            set_paused(&tx, &scope, op == "diary_failed")?;
            Ok(json!({"ok":true}))
        }
        _ => return Err(Invalid("不支持的日记操作")),
    };
    match result {
        Ok(value) => {
            tx.commit()?;
            Ok(value)
        }
        Err(err @ Error::Pause(_)) => {
            set_paused(&tx, &scope, true)?;
            tx.commit()?;
            Err(err)
        }
        Err(err) => Err(err),
    }
}

fn set_paused(db: &Connection, s: &Scope<'_>, paused: bool) -> DiaryResult<()> {
    db.execute("DELETE FROM app_settings WHERE key=?", [&s.key])?;
    db.execute(
        "INSERT INTO diary_budget(session_id,persona_id,day,paused) VALUES(?,?,date('now'),?)
        ON CONFLICT(session_id,persona_id) DO UPDATE SET paused=excluded.paused",
        params![s.session, s.persona, paused],
    )?;
    Ok(())
}

pub(crate) fn context_rows(db: &Connection, session: &str, persona: &str) -> Result<Value, String> {
    list(
        db,
        &Scope {
            session,
            persona,
            key: String::new(),
        },
    )
    .map_err(|err| err.to_string())
}

fn list(db: &Connection, s: &Scope<'_>) -> DiaryResult<Value> {
    let mut diaries = db.prepare(
        "SELECT id,body,first_seq,last_seq FROM diaries
        WHERE session_id=? AND persona_id=? AND valid=1 AND session_id NOT LIKE 'onebot:%'
        AND NOT EXISTS(SELECT 1 FROM diary_sources ds JOIN messages m ON m.id=ds.message_id
            WHERE ds.diary_id=diaries.id AND (m.memory_origin NOT IN ('app','native') OR m.excluded OR m.transient))
        ORDER BY first_seq,id",
    )?;
    let mut sources = db.prepare(
        "SELECT m.seq FROM diary_sources ds JOIN messages m ON m.id=ds.message_id
        WHERE ds.diary_id=? AND m.session_id=? ORDER BY m.seq",
    )?;
    let mut rows = diaries.query([s.session, s.persona])?;
    let mut output = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let seqs = sources
            .query_map([id.as_str(), s.session], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        output.push(
            json!({"id":id,"body":row.get::<_,String>(1)?,"first_seq":row.get::<_,i64>(2)?,
            "last_seq":row.get::<_,i64>(3)?,"seqs":seqs}),
        );
    }
    Ok(Value::Array(output))
}

fn tokens(content: &str) -> i64 {
    let ascii = content.bytes().filter(u8::is_ascii).count();
    (content.chars().count() - ascii + ascii.div_ceil(4)) as i64
}

fn fingerprint(source: &Value) -> String {
    format!("{:x}", Sha256::digest(source.to_string().as_bytes()))
}

// New commits have a turn ID. Legacy imports may use adjacent user/assistant rows
// without a turn ID. Never join across a missing or excluded half of a turn.
const PAIRS: &str = "SELECT u.id,u.seq,u.text,a.id,a.seq,a.text FROM messages u
    JOIN messages a ON a.session_id=u.session_id AND a.seq=u.seq+1 AND a.turn_id IS u.turn_id
    WHERE u.session_id=?1 AND u.persona_id=?2 AND a.persona_id=?2
    AND u.type='message' AND a.type='message' AND u.role='user' AND a.role='assistant'
    AND u.excluded=0 AND u.transient=0 AND a.excluded=0 AND a.transient=0
    AND u.session_id NOT LIKE 'onebot:%' AND u.memory_origin IN ('native','app') AND a.memory_origin=u.memory_origin
    AND u.text IS NOT NULL AND a.text IS NOT NULL
    AND NOT EXISTS(SELECT 1 FROM diary_sources ds JOIN diaries d ON d.id=ds.diary_id
        WHERE ds.message_id IN (u.id,a.id) AND d.valid=1 AND d.session_id=?1 AND d.persona_id=?2)
    ORDER BY u.seq";

fn prepare(db: &Connection, s: &Scope<'_>, req: &Value) -> DiaryResult<Value> {
    let manual = req["manual"].as_bool().ok_or(BAD)?;
    let threshold = req["threshold"].as_i64().filter(|v| *v >= 0).ok_or(BAD)?;
    let source_limit = match req.get("context_tokens") {
        Some(value) => {
            value
                .as_i64()
                .filter(|n| (1024..=2097152).contains(n))
                .ok_or(BAD)?
                - OVERHEAD
        }
        None => MAX_SOURCE,
    }
    .min(MAX_SOURCE);
    let paused = db
        .query_row(
            "SELECT paused FROM diary_budget WHERE session_id=? AND persona_id=?",
            [s.session, s.persona],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    if paused && !manual {
        return Ok(Value::Null);
    }
    let pending = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_settings WHERE key=?)",
        [&s.key],
        |r| r.get::<_, bool>(0),
    )?;
    if pending {
        return Ok(Value::Null);
    }
    let mut query = db.prepare(PAIRS)?;
    let mut rows = query.query([s.session, s.persona])?;
    let mut selected = Vec::new();
    let mut total = 0i64;
    let mut cost = 0i64;
    let mut previous = None;
    let mut full = false;
    while let Some(row) = rows.next()? {
        // Delay inclusion until another complete turn exists, retaining the latest one.
        if let Some((pair, weight)) = previous.take() {
            if selected.len() >= MAX_PAIRS * 2 || cost + weight > source_limit {
                full = true;
            }
            if !full {
                selected.extend(pair);
                cost += weight;
            }
        }
        let user: String = row.get(2)?;
        let answer: String = row.get(5)?;
        let weight = tokens(&user) + tokens(&answer) + 8;
        total = total.saturating_add(weight);
        if full && (manual || total >= threshold) {
            break;
        }
        let pair = [
            json!({"id":row.get::<_,String>(0)?,"seq":row.get::<_,i64>(1)?,"role":"user","content":user}),
            json!({"id":row.get::<_,String>(3)?,"seq":row.get::<_,i64>(4)?,"role":"assistant","content":answer}),
        ];
        previous = Some((pair, weight));
    }
    if !manual && total < threshold {
        return Ok(Value::Null);
    }
    if selected.is_empty() {
        if full {
            return Err(Pause("最早一轮对话超出日记整理容量，已暂停整理"));
        }
        return Ok(Value::Null);
    }
    let charge = cost + OVERHEAD;
    let spent: i64 = db.query_row(
        "SELECT coalesce(sum(spent),0) FROM diary_budget WHERE session_id=? AND day=date('now')",
        [s.session],
        |r| r.get(0),
    )?;
    if spent.saturating_add(charge) > DAILY {
        return Err(Pause("本会话今日日记额度不足，已暂停整理"));
    }
    db.execute("INSERT INTO diary_budget(session_id,persona_id,day,spent,paused) VALUES(?,?,date('now'),?,0)
        ON CONFLICT(session_id,persona_id) DO UPDATE SET day=excluded.day, paused=0,
        spent=CASE WHEN diary_budget.day=excluded.day THEN diary_budget.spent ELSE 0 END + excluded.spent",
        params![s.session,s.persona,charge])?;
    let source = Value::Array(selected);
    db.execute(
        "INSERT INTO app_settings(key,value) VALUES(?,?)",
        params![s.key, fingerprint(&source)],
    )?;
    Ok(json!({"persona_id":s.persona,"source":source,"token_cost":charge}))
}

fn finish(db: &Connection, s: &Scope<'_>, req: &Value) -> DiaryResult<Value> {
    let reserved: String = db
        .query_row(
            "SELECT value FROM app_settings WHERE key=?",
            [&s.key],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Invalid("没有待提交的日记或日记已保存"))?;
    let source = req["source"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= MAX_PAIRS * 2)
        .ok_or(STALE)?;
    if fingerprint(&req["source"]) != reserved {
        return Err(STALE);
    }
    let body = req["body"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.contains('\0') && v.len() <= 65_536)
        .ok_or(Pause("日记内容无效，已暂停整理"))?;
    let mut verify=db.prepare("SELECT EXISTS(SELECT 1 FROM messages m WHERE m.id=?1 AND m.session_id=?2 AND m.persona_id=?3
        AND m.seq=?4 AND m.role=?5 AND m.text=?6 AND m.type='message' AND m.excluded=0 AND m.transient=0
        AND NOT EXISTS(SELECT 1 FROM diary_sources ds JOIN diaries d ON d.id=ds.diary_id
            WHERE ds.message_id=m.id AND d.valid=1 AND d.session_id=?2 AND d.persona_id=?3))")?;
    let mut cost = 0;
    for item in source {
        let text = item["content"].as_str().ok_or(STALE)?;
        let visible = verify.query_row(
            params![
                field(item, "id")?,
                s.session,
                s.persona,
                item["seq"].as_i64(),
                field(item, "role")?,
                text
            ],
            |r| r.get::<_, bool>(0),
        )?;
        if !visible {
            return Err(STALE);
        }
        cost += tokens(text) + 4;
    }
    if tokens(body) + 4 >= cost {
        return Err(Pause("日记没有节省上下文容量，已暂停整理"));
    }
    let first = source
        .first()
        .and_then(|v| v["seq"].as_i64())
        .ok_or(STALE)?;
    let last = source.last().and_then(|v| v["seq"].as_i64()).ok_or(STALE)?;
    let id: String = db.query_row(
        "INSERT INTO diaries(id,session_id,persona_id,body,first_seq,last_seq)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?) RETURNING id",
        params![s.session, s.persona, body, first, last],
        |r| r.get(0),
    )?;
    let mut attach = db.prepare("INSERT INTO diary_sources(diary_id,message_id) VALUES(?,?)")?;
    for item in source {
        attach.execute([id.as_str(), field(item, "id")?])?;
    }
    db.execute("DELETE FROM app_settings WHERE key=?", [&s.key])?;
    Ok(json!({"id":id,"first_seq":first,"last_seq":last}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, String) {
        let root = tempfile::tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let snap = crate::chat::command(root.path(), &json!({"op":"snapshot"})).unwrap();
        let session = snap["sessions"][0]["id"].as_str().unwrap().to_owned();
        add(root.path(), &session, "first");
        add(root.path(), &session, "second");
        (root, session)
    }
    fn add(dir: &Path, session: &str, turn: &str) {
        crate::chat::command(dir,&json!({"op":"commit","session_id":session,"persona_id":"default","turn_id":turn,
            "user":format!("{turn} 我喜欢安静的湖边步道"),"assistant":"下次出发前可以查看当天的天气。","reasoning":"不写入日记"})).unwrap();
    }
    fn request(sid: &str) -> Value {
        json!({"op":"diary_prepare","session_id":sid,"threshold":1,"manual":false})
    }
    fn submit(sid: &str, plan: &Value) -> Value {
        json!({"op":"diary_finish","session_id":sid,"persona_id":plan["persona_id"],"source":plan["source"],"body":"喜欢湖边步道"})
    }

    #[test]
    fn threshold_source_changes_and_replay() {
        let (root, sid) = setup();
        let dir = root.path();
        let mut high = request(&sid);
        high["threshold"] = json!(1_000_000);
        assert!(command(dir, &high).unwrap().is_null());
        let plan = command(dir, &request(&sid)).unwrap();
        assert_eq!(plan["source"].as_array().unwrap().len(), 2);
        assert_eq!(plan["source"][1]["seq"], 2);
        assert!(!plan.to_string().contains("不写入日记"));
        add(dir, &sid, "third");
        let save = submit(&sid, &plan);
        command(dir, &save).unwrap();
        assert!(command(dir, &save).is_err());
        let list = json!({"op":"diaries","session_id":sid});
        assert_eq!(command(dir, &list).unwrap()[0]["seqs"], json!([1, 2]));
        let mut query = json!({"op":"context","session_id":sid,"query":"first"});
        assert_eq!(
            crate::chat::command(dir, &query).unwrap()["recall"],
            json!([])
        );
        query["op"] = json!("search");
        assert_eq!(crate::chat::command(dir, &query).unwrap()[0]["seq"], 1);
        let db = crate::open(dir).unwrap();
        db.execute("UPDATE messages SET excluded=1 WHERE seq=2", [])
            .unwrap();
        assert_eq!(command(dir, &list).unwrap(), json!([]));
        let next = command(dir, &request(&sid)).unwrap();
        assert_eq!(next["source"][0]["seq"], 3);
        db.execute("UPDATE messages SET text='已修改' WHERE seq=3", [])
            .unwrap();
        assert!(command(dir, &submit(&sid, &next)).is_err());
        assert!(command(dir, &request(&sid)).unwrap().is_null());
        assert_eq!(command(dir, &list).unwrap(), json!([]));
    }

    #[test]
    fn concurrent_prepare_reserves_once_and_failure_requires_resume() {
        let (root, sid) = setup();
        let dir = root.path();
        let req = request(&sid);
        let plans = std::thread::scope(|scope| {
            let a = scope.spawn(|| command(dir, &req).unwrap());
            let b = scope.spawn(|| command(dir, &req).unwrap());
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert_ne!(plans[0].is_null(), plans[1].is_null());
        let active = plans.iter().find(|v| !v.is_null()).unwrap();
        let db = crate::open(dir).unwrap();
        let spent = db
            .query_row("SELECT spent FROM diary_budget", [], |r| r.get::<_, i64>(0))
            .unwrap();
        assert_eq!(active["token_cost"], spent);
        command(
            dir,
            &json!({"op":"diary_failed","session_id":sid,"persona_id":"default"}),
        )
        .unwrap();
        assert!(command(dir, &req).unwrap().is_null());
        command(dir, &json!({"op":"diary_resume","session_id":sid})).unwrap();
        let new_plan = command(dir, &req).unwrap();
        let mut fail = submit(&sid, &new_plan);
        fail["body"] = json!("过长".repeat(300));
        assert!(command(dir, &fail).is_err());
        assert!(command(dir, &req).unwrap().is_null());
        assert_eq!(
            db.query_row("SELECT count(*) FROM diaries", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn manual_retry_cannot_bypass_shared_daily_budget() {
        let (root, sid) = setup();
        let dir = root.path();
        let db = crate::open(dir).unwrap();
        db.execute("INSERT INTO diary_budget(session_id,persona_id,day,spent) VALUES(?,'other',date('now'),20000)",[&sid]).unwrap();
        let mut req = request(&sid);
        assert!(command(dir, &req).is_err());
        assert!(command(dir, &req).unwrap().is_null());
        req["manual"] = json!(true);
        assert!(command(dir, &req).is_err());
        db.execute("UPDATE diary_budget SET day=date('now','-1 day')", [])
            .unwrap();
        assert!(command(dir, &req).unwrap().is_object());
    }
}
