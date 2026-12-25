//! Local extractive summaries. Raw history remains the source of truth.
use super::*;

const FIELDS: [&str; 6] = [
    "qq",
    "wechat",
    "bilibili_uid",
    "phone",
    "address",
    "birthday",
];
const BAD: Failure = Input("请检查主人资料、生日或 QQ 名单格式");

fn valid_id(id: &str) -> bool {
    !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok()
}

fn validate(db: &Connection, cfg: &Value) -> ChatResult<()> {
    let owner = cfg["owner"].as_object().ok_or(BAD)?;
    if owner.keys().any(|k| !FIELDS.contains(&k.as_str()))
        || !cfg["share_owner"].is_boolean()
        || !cfg["enabled"].is_boolean()
        || !cfg["qq_transient"].is_boolean()
        || !cfg["qq_paused"].is_boolean()
    {
        return Err(BAD);
    }
    for (key, value) in owner {
        let text = value.as_str().ok_or(BAD)?;
        if text.is_empty() {
            continue;
        }
        if text.chars().any(char::is_control)
            || text.chars().count() > if key == "address" { 256 } else { 80 }
        {
            return Err(BAD);
        }
        match key.as_str() {
            "qq" | "bilibili_uid" if !valid_id(text) => return Err(BAD),
            "birthday"
                if text.len() != 10
                    || !db.query_row("SELECT date(?1,'+0 days') IS ?1", [text], |r| {
                        r.get::<_, bool>(0)
                    })? =>
            {
                return Err(BAD);
            }
            _ => {}
        }
    }
    let ids = cfg["qq_allowlist"]
        .as_array()
        .filter(|ids| ids.len() <= 256)
        .ok_or(BAD)?;
    for (i, id) in ids.iter().enumerate() {
        if !id.as_str().is_some_and(valid_id) || ids[..i].contains(id) {
            return Err(BAD);
        }
    }
    Ok(())
}

fn policy(db: &Connection) -> ChatResult<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM app_settings WHERE key='people_memory'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut cfg: Value = match raw {
        Some(s) => serde_json::from_str(&s).map_err(|_| BAD)?,
        None => {
            json!({"owner":{},"share_owner":false,"enabled":true,"qq_allowlist":[],"revision":0})
        }
    };
    for key in ["qq_transient", "qq_paused"] {
        if cfg.get(key).is_none() {
            cfg.as_object_mut()
                .ok_or(BAD)?
                .insert(key.into(), json!(false));
        }
    }
    validate(db, &cfg)?;
    Ok(cfg)
}

pub(crate) fn portable(db: &Connection) -> Option<String> {
    let cfg = policy(db).ok()?;
    Some(
        json!({"qq_allowlist":cfg["qq_allowlist"],"enabled":cfg["enabled"],
        "qq_paused":cfg["qq_paused"],"qq_transient":cfg["qq_transient"]})
        .to_string(),
    )
}

pub(crate) fn restore(db: &Connection, raw: Option<&str>, rollback: bool) -> Option<()> {
    let mut next = policy(db).ok()?;
    next["op"] = json!("save_people");
    if let Some(raw) = raw {
        if raw.len() > 16384 {
            return None;
        }
        let mut cfg: Value = serde_json::from_str(raw).ok()?;
        if cfg.as_object()?.len() != 4 {
            return None;
        }
        cfg["owner"] = json!({});
        cfg["share_owner"] = json!(false);
        validate(db, &cfg).ok()?;
        if !rollback {
            let local = next["qq_allowlist"].as_array()?;
            let imported = cfg["qq_allowlist"].as_array()?;
            if !local.is_empty() {
                let overlap: Vec<_> = local
                    .iter()
                    .filter(|id| imported.is_empty() || imported.contains(id))
                    .cloned()
                    .collect();
                if overlap.is_empty() {
                    cfg["qq_paused"] = json!(true);
                    cfg["qq_allowlist"] = next["qq_allowlist"].clone();
                } else {
                    cfg["qq_allowlist"] = json!(overlap);
                }
            }
            cfg["qq_paused"] = json!(next["qq_paused"] == true || cfg["qq_paused"] == true);
            cfg["qq_transient"] =
                json!(next["qq_transient"] == true || cfg["qq_transient"] == true);
            cfg["enabled"] = json!(next["enabled"] == true && cfg["enabled"] == true);
        }
        for k in ["qq_allowlist", "qq_paused", "qq_transient", "enabled"] {
            next[k] = cfg[k].take();
        }
    } else {
        next["qq_paused"] = json!(true);
    }
    settings(db, &next).ok()?;
    Some(())
}

pub(super) fn settings(db: &Connection, req: &Value) -> ChatResult<Value> {
    let old = policy(db)?;
    if req["op"] == "get_people" {
        return Ok(old);
    }
    if old["revision"] != req["revision"] {
        return Err(Input("人物设置已变更，请刷新"));
    }
    let next = json!({"owner":req["owner"],"share_owner":req["share_owner"],"enabled":req["enabled"],
        "qq_transient":req.get("qq_transient").unwrap_or(&old["qq_transient"]),
        "qq_paused":req.get("qq_paused").unwrap_or(&old["qq_paused"]),
        "qq_allowlist":req["qq_allowlist"],"revision":old["revision"].as_i64().and_then(|n|n.checked_add(1)).ok_or(BAD)?});
    validate(db, &next)?;
    if next["enabled"] != old["enabled"]
        || next["qq_allowlist"] != old["qq_allowlist"]
        || next["qq_paused"] != old["qq_paused"]
    {
        db.execute_batch("DELETE FROM daily_memory; DELETE FROM memory_pending;")?;
        if next["enabled"] == true {
            db.execute_batch("INSERT INTO memory_pending SELECT id,session_id FROM messages WHERE type='message' AND role='user' ORDER BY rowid")?;
        }
    }
    if next["qq_transient"] == true {
        db.execute(
            "UPDATE delivery_receipts SET candidate=NULL,voice=NULL WHERE candidate IS NOT NULL AND
            (?1 OR (json_array_length(?2)>0 AND sender NOT IN (SELECT value FROM json_each(?2))))",
            params![next["qq_paused"] == true, next["qq_allowlist"].to_string()],
        )?;
    }
    db.execute("INSERT INTO app_settings(key,value) VALUES('people_memory',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[next.to_string()])?;
    Ok(next)
}

pub(super) fn archive_sender(db: &Connection, sid: &str, sender: Option<&str>) -> ChatResult<bool> {
    if !sid.starts_with("onebot:") {
        return Ok(true);
    }
    let cfg = policy(db)?;
    Ok(cfg["qq_transient"] != true || person(sid, sender, &cfg, "native").is_some())
}

fn person<'a>(sid: &'a str, sender: Option<&'a str>, cfg: &Value, origin: &str) -> Option<&'a str> {
    if origin == "unknown" || sid.starts_with("design:") {
        return None;
    }
    if !sid.starts_with("onebot:") && origin != "qq" {
        return Some("app");
    }
    if cfg["qq_paused"] == true {
        return None;
    }
    let id = sender
        .or_else(|| sid.split_once(":private:").map(|(_, v)| v))
        .filter(|id| valid_id(id))?;
    let allowed = cfg["qq_allowlist"].as_array()?;
    (allowed.is_empty() || allowed.iter().any(|v| v == id)).then_some(id)
}

// Keep decisions, preferences and dates before incidental conversation. The budget
// is in Unicode characters, not UTF-8 bytes. Restore chronology after selection.
fn extract(text: &str, budget: usize) -> String {
    let mut parts = Vec::new();
    for (i, part) in text
        .split_inclusive(['。', '！', '？', '；', '\n', '!', '?', ';'])
        .enumerate()
    {
        let part = part.trim();
        if part.is_empty() || part.starts_with("[[img:") || part.starts_with("[[voice:") {
            continue;
        }
        let weight = [
            "记住", "喜欢", "不要", "讨厌", "生日", "决定", "计划", "约定", "需要", "完成", "明天",
            "地址", "名字", "偏好", "待办", "希望", "提醒", "prefer", "remember",
        ]
        .iter()
        .filter(|word| part.contains(**word))
        .count()
            * 3
            + usize::from(part.bytes().any(|b| b.is_ascii_digit()));
        parts.push((weight, i, part));
    }
    parts.sort_unstable_by_key(|&(w, i, _)| std::cmp::Reverse((w, i)));
    let mut left = budget;
    let mut kept = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, i, part) in parts {
        if left == 0 {
            break;
        }
        if !seen.insert(part) {
            continue;
        }
        let piece: String = part.chars().take(left).collect();
        left -= piece.chars().count();
        kept.push((i, piece));
        left = left.saturating_sub(1);
    }
    kept.sort_unstable_by_key(|(i, _)| *i);
    kept.into_iter()
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn maintain(db: &Connection, sid: Option<&str>) -> ChatResult<Value> {
    let cfg = policy(db)?;
    if cfg["enabled"] != true {
        db.execute("DELETE FROM memory_pending", [])?;
        return Ok(json!({"pending":false}));
    }
    let today = string_date(db)?;
    let mut stmt = db.prepare(
        "SELECT u.id,u.session_id,coalesce(u.persona_id,'default'),u.sender,date(u.ts,'localtime'),
        substr(u.text,1,4096),u.memory_origin,u.excluded OR u.transient
        FROM memory_pending q JOIN messages u ON q.message_id=u.id
        WHERE (?1 IS NULL OR q.session_id=?1) ORDER BY q.rowid LIMIT 128",
    )?;
    let batch = stmt
        .query_map([sid], |r| {
            Ok((
                string(r, 0)?,
                string(r, 1)?,
                string(r, 2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                string(r, 6)?,
                r.get::<_, bool>(7)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, session, persona, sender, day, user, origin, excluded) in batch {
        db.execute("DELETE FROM memory_pending WHERE message_id=?", [&id])?;
        let Some(who) = person(&session, sender.as_deref(), &cfg, &origin) else {
            continue;
        };
        let (Some(day), Some(user)) = (day, user) else {
            continue;
        };
        if excluded {
            continue;
        }
        let prior:String=db.query_row("SELECT body FROM daily_memory WHERE session_id=? AND persona=? AND person=? AND day=?",
            params![session,persona,who,day],|r|r.get(0)).optional()?.unwrap_or_default();
        let input = extract(&user, 256);
        if input.is_empty() {
            continue;
        }
        let body = extract(&format!("{prior}\n{input}"), 4096);
        if body.is_empty() {
            continue;
        }
        db.execute("INSERT INTO daily_memory(session_id,persona,person,day,body) VALUES(?,?,?,?,?)
            ON CONFLICT(session_id,persona,person,day) DO UPDATE SET body=excluded.body,compressed=0",
            params![session,persona,who,day,body])?;
        db.execute(
            "INSERT OR IGNORE INTO memory_sources VALUES(?,?,?,?,?)",
            params![id, session, persona, who, day],
        )?;
    }
    let mut due=db.prepare("SELECT rowid,body FROM daily_memory d WHERE compressed=0 AND day<?1 AND (?2 IS NULL OR session_id=?2)
        AND NOT EXISTS(SELECT 1 FROM memory_pending p WHERE p.session_id=d.session_id) LIMIT 256")?;
    let days = due
        .query_map(params![today, sid], |r| {
            Ok((r.get::<_, i64>(0)?, string(r, 1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = days.len() == 256
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_pending WHERE ?1 IS NULL OR session_id=?1)",
            [sid],
            |r| r.get::<_, bool>(0),
        )?;
    for (row, body) in days {
        let target = (body.chars().count() * 3 / 10).max(1);
        db.execute(
            "UPDATE daily_memory SET body=?,compressed=1 WHERE rowid=?",
            params![extract(&body, target), row],
        )?;
    }
    Ok(json!({"pending":more}))
}

fn string_date(db: &Connection) -> ChatResult<String> {
    Ok(db.query_row("SELECT date('now','localtime')", [], |r| r.get(0))?)
}

fn summaries(db: &Connection, s: &Session<'_>, who: Option<&str>, past: bool) -> ChatResult<Value> {
    let mut data=rows(db,"SELECT day,person,body,compressed FROM daily_memory WHERE session_id=? AND persona=?
        AND (?3 IS NULL OR person=?3) AND (?4=0 OR compressed=1) ORDER BY day DESC,rowid DESC LIMIT 60",
        params![s.id,s.persona,who,past],|r|Ok(json!({"date":string(r,0)?,"person":string(r,1)?,"body":string(r,2)?,"compressed":r.get::<_,bool>(3)?})))?;
    if !past {
        let mut stmt=db.prepare("SELECT m.seq FROM memory_sources x JOIN messages m ON m.id=x.message_id
            WHERE x.session_id=? AND x.persona=? AND x.person=? AND x.day=? AND m.excluded=0 AND m.transient=0
            ORDER BY m.seq DESC LIMIT 64")?;
        for day in &mut data {
            let mut ids = stmt
                .query_map(
                    params![
                        s.id,
                        s.persona,
                        day["person"].as_str(),
                        day["date"].as_str()
                    ],
                    |r| r.get::<_, i64>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ids.reverse();
            day["seqs"] = json!(ids);
        }
    }
    Ok(Value::Array(data))
}

pub(super) fn list(db: &Connection, s: &Session<'_>) -> ChatResult<Value> {
    maintain(db, Some(s.id))?;
    summaries(db, s, None, false)
}

pub(super) fn context(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    maintain(db, Some(s.id))?;
    let cfg = policy(db)?;
    let sender = req["sender_qq"].as_str();
    let local = req["external"] != true && !s.id.starts_with("onebot:");
    let owner = local || sender.is_some_and(|id| cfg["owner"]["qq"] == id);
    let mut result = json!({"owner":owner,"daily":[],"person":null});
    if local && cfg["share_owner"] == true {
        result["profile"] = cfg["owner"].clone();
    }
    if let Some(who) = person(s.id, sender, &cfg, "native") {
        result["person"] = json!(who);
        if cfg["enabled"] == true && req["recall_tokens"] != 0 {
            result["daily"] = summaries(db, s, Some(who), true)?;
        }
    }
    Ok(result)
}
