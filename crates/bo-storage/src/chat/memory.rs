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
        || !cfg["owner_chat_memory"].is_boolean()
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
    // Existing QQ bindings predate permission to recall app chats in private messages.
    if cfg.get("owner_chat_memory").is_none() {
        cfg["owner_chat_memory"] = json!(!cfg["owner"]["qq"].as_str().is_some_and(valid_id));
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
        cfg["owner_chat_memory"] = json!(false);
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
        "owner_chat_memory":req.get("owner_chat_memory").unwrap_or(&old["owner_chat_memory"]),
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
    let id = sender
        .or_else(|| sid.split_once(":private:").map(|(_, v)| v))
        .filter(|id| valid_id(id))?;
    allowed_qq(cfg, id)
}

fn allowed_qq<'a>(cfg: &Value, id: &'a str) -> Option<&'a str> {
    if cfg["qq_paused"] == true {
        return None;
    }
    let allowed = cfg["qq_allowlist"].as_array()?;
    (allowed.is_empty() || allowed.iter().any(|v| v == id)).then_some(id)
}

// Only the derived daily layer excludes clear work requests. The raw session
// remains intact, including its ordinary history and explicit search.
fn work_request(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("```")
        || [
            "帮我写代码",
            "帮我改代码",
            "帮我调试",
            "修复这个报错",
            "修复编译错误",
            "跑单元测试",
            "写一份周报",
            "帮我写周报",
            "整理会议纪要",
            "生成办公表格",
            "制作ppt",
            "implement this function",
            "fix this bug",
            "debug this code",
            "draft a status report",
            "write meeting minutes",
        ]
        .iter()
        .any(|pattern| lower.contains(pattern))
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
        if excluded || session.starts_with("agent:") || work_request(&user) {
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

// Repeated feedback is weaker than an explicit preference. A contrary
// observation immediately breaks the streak, even before a new habit forms.
#[derive(Default)]
struct Feedback {
    latest: Option<&'static str>,
    repeated: bool,
    stopped: bool,
}

impl Feedback {
    fn observe(&mut self, value: &'static str) {
        if self.stopped {
            return;
        }
        if let Some(latest) = self.latest {
            self.repeated = latest == value;
            self.stopped = true;
        } else {
            self.latest = Some(value);
        }
    }

    fn preference(self) -> Option<String> {
        self.latest
            .filter(|_| self.repeated)
            .map(|v| format!("近期多次反馈：{v}"))
    }
}

/// Evaluate only locally; callers never receive persona text or past messages.
pub fn group_topic(dir: &Path, sid: &str, sender: u64, question: &str) -> bool {
    if sender == 0 || !sid.starts_with("onebot:") || !sid.contains(":group:") {
        return false;
    }
    let check = || -> ChatResult<bool> {
        let db = crate::open(dir)?;
        // Match receive_media_segment's initial persona without creating a session.
        // A deleted session still has an id and must never inherit the fallback.
        let (persona, revision, prompt, existing) = db.query_row(
            "SELECT p.id,p.revision,p.prompt,s.id IS NOT NULL FROM (SELECT ?1 AS sid) incoming
             LEFT JOIN sessions s ON s.id=incoming.sid
             JOIN personas p ON p.id=CASE WHEN s.id IS NULL THEN 'default' ELSE s.current_persona_id END
             WHERE s.deleted_at IS NULL",
            [sid], |r| Ok((string(r, 0)?, r.get::<_, i64>(1)?, string(r, 2)?, r.get::<_, bool>(3)?)),
        )?;
        let question = question
            .chars()
            .take(512)
            .collect::<String>()
            .to_ascii_lowercase();
        for line in prompt.lines() {
            let Some((label, list)) = line.split_once(['：', ':']) else {
                continue;
            };
            if !matches!(label.trim(), "兴趣" | "爱好" | "擅长" | "关注话题") {
                continue;
            }
            for topic in list
                .split(['、', '，', ',', '；', ';', '。'])
                .map(str::trim)
            {
                if (2..=32).contains(&topic.chars().count())
                    && question.contains(&topic.to_ascii_lowercase())
                {
                    return Ok(true);
                }
            }
        }
        if !existing {
            return Ok(false);
        }
        let cfg = policy(&db)?;
        let who = sender.to_string();
        if cfg["enabled"] != true || person(sid, Some(&who), &cfg, "qq").is_none() {
            return Ok(false);
        }
        let mut stmt = db.prepare(
            "SELECT substr(u.text,1,512) FROM messages u JOIN messages a
             ON a.session_id=u.session_id AND a.seq=u.seq+1 AND a.turn_id=u.turn_id
             WHERE u.session_id=?1 AND u.sender=?2 AND a.sender=u.sender AND u.persona_id=?3
             AND a.persona_id=u.persona_id AND u.persona_revision=CAST(?4 AS TEXT)
             AND a.persona_revision=u.persona_revision AND u.role='user' AND a.role='assistant'
             AND u.type='message' AND a.type='message' AND u.excluded=0 AND a.excluded=0
             AND u.transient=0 AND a.transient=0 AND u.memory_origin='native' AND a.memory_origin='native'
             AND u.ts>=datetime('now','-7 days') ORDER BY u.seq DESC LIMIT 12")?;
        let mut rows = stmt.query(params![sid, who, persona, revision])?;
        let mut topic = question;
        for filler in [
            "怎么办",
            "为什么",
            "怎么样",
            "能不能",
            "怎么",
            "这个",
            "那个",
            "上次",
            "之前",
            "可以",
            "什么",
            "有没有",
            "语音转写",
        ] {
            topic = topic.replace(filler, " ");
        }
        let chars: Vec<_> = topic.chars().collect();
        let phrases: Vec<String> = chars
            .windows(4)
            .filter(|w| w.iter().all(|c| c.is_alphanumeric()))
            .map(|w| w.iter().collect())
            .collect();
        while let Some(row) = rows.next()? {
            let text = string(row, 0)?;
            let prior = text
                .split("[[")
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if phrases.iter().any(|p| prior.contains(p)) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    check().unwrap_or(false)
}

// A group sender may be the owner without the audience being private.
fn owner_peer<'a>(sid: &str, cfg: &'a Value, req: &Value) -> Option<&'a str> {
    let qq = cfg["owner"]["qq"].as_str().filter(|v| valid_id(v))?;
    if cfg["owner_chat_memory"] != true
        || req["scheduled"] == true
        || req["total_tokens"] == 0
        || allowed_qq(cfg, qq).is_none()
    {
        return None;
    }
    let local = req["external"] != true && req["sender_qq"].is_null() && !sid.contains(':');
    let private = req["sender_qq"] == qq && owner_private(sid, qq);
    (local || private).then_some(qq)
}

fn owner_private(sid: &str, qq: &str) -> bool {
    sid.strip_prefix("onebot:")
        .and_then(|s| s.split_once(":private:"))
        .is_some_and(|(bot, peer)| valid_id(bot) && peer == qq)
}

struct Statement {
    text: String,
    channel: bool,
    other: bool,
    day: String,
}

// Only read eligible user statements; never merge session histories or their sequence numbers.
fn statements(
    db: &Connection,
    s: &Session<'_>,
    who: &str,
    current: Option<&str>,
    peer: Option<&str>,
) -> ChatResult<Vec<Statement>> {
    let scope = if peer.is_some() {
        "m.memory_origin='native' AND (
            (x.person='app' AND m.sender IS NULL AND instr(m.session_id,':')=0) OR
            (x.person=?4 AND m.sender=?4 AND m.session_id GLOB 'onebot:*:private:' || ?4))
         ORDER BY m.rowid DESC"
    } else {
        "m.session_id=?4 AND x.person=?5 ORDER BY m.seq DESC"
    };
    let mut stmt = db.prepare(&format!(
        "SELECT substr(m.text,1,512),m.session_id,x.day FROM messages m
         JOIN memory_sources x ON x.message_id=m.id AND x.session_id=m.session_id
         JOIN sessions src ON src.id=m.session_id AND src.deleted_at IS NULL
         WHERE x.persona=?1 AND m.persona_id=?1 AND m.persona_revision=CAST(?2 AS TEXT)
         AND m.role='user' AND m.type='message' AND m.transient=0 AND m.excluded=0
         AND m.memory_origin!='unknown' AND m.turn_id IS NOT NULL AND m.turn_id IS NOT ?3
         AND m.text NOT LIKE '[定时计划，非用户实时发言]%' AND {scope} LIMIT 256"
    ))?;
    let mut rows = if let Some(qq) = peer {
        stmt.query(params![s.persona, s.revision, current, qq])?
    } else {
        stmt.query(params![s.persona, s.revision, current, s.id, who])?
    };
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let sid = string(row, 1)?;
        let channel = sid.starts_with("onebot:");
        if channel && peer.is_some_and(|qq| !owner_private(&sid, qq)) {
            continue;
        }
        result.push(Statement {
            text: string(row, 0)?,
            channel,
            other: sid != s.id,
            day: string(row, 2)?,
        });
    }
    Ok(result)
}

fn owner_memories(sources: &[Statement], req: &Value) -> ChatResult<Vec<String>> {
    let query = req["query"].as_str().unwrap_or_default();
    let terms = retrieval::image_terms(query);
    let mut budget = number(req, "recall_tokens", 800, 0, 4000)?
        .min(number(req, "total_tokens", 12000, 0, i64::MAX)? / 3) as usize;
    if terms.is_empty() || budget == 0 {
        return Ok(Vec::new());
    }
    let mut ranked = Vec::new();
    for source in sources.iter().filter(|row| row.other) {
        let text = extract(&source.text, 256);
        let lower = text.to_ascii_lowercase();
        let hits = terms
            .iter()
            .filter(|term| lower.contains(term.as_str()))
            .count();
        if hits > 0 && !text.contains("[[") && !work_request(&text) {
            ranked.push((hits, source, retrieval::snippet(&text, &terms)));
        }
    }
    ranked.sort_by_key(|(hits, _, _)| std::cmp::Reverse(*hits));
    let mut seen = std::collections::HashSet::new();
    let mut memories = Vec::new();
    for (_, source, text) in ranked {
        if !seen.insert(text.clone()) {
            continue;
        }
        let origin = if source.channel {
            "QQ 私聊"
        } else {
            "应用对话"
        };
        let note = format!(
            "[主人在{origin}的发言 · {}，仅供参考，以最新更正为准] {text}",
            source.day
        );
        let cost = retrieval::token_cost(&note) + 6;
        if cost <= budget {
            budget -= cost;
            memories.push(note);
            if memories.len() == 3 {
                break;
            }
        }
    }
    Ok(memories)
}

fn interaction(sources: &[Statement]) -> Vec<String> {
    let mut name = None;
    let mut length = None;
    let mut order = None;
    let mut detail = Feedback::default();
    let mut examples = Feedback::default();
    let mut example_setting = None;
    for source in sources {
        let text = &source.text;
        // Normalize only the standalone OneBot transcript envelope, including
        // the old space separator. The archive and attribution stay untouched.
        let text = if source.channel {
            let trimmed = text.trim();
            match trimmed.strip_prefix("[语音]") {
                Some(tail) => {
                    let Some(spoken) = tail.trim_start().strip_prefix("[语音转写] ") else {
                        continue;
                    };
                    if spoken.contains("[语音") {
                        continue;
                    }
                    spoken.trim()
                }
                None if trimmed.contains("[语音转写]") => continue,
                None => trimmed,
            }
        } else {
            text.as_str()
        };
        // Only standalone feedback counts. Quotes, embedded snippets and
        // repeated phrases within one message cannot establish a habit.
        match text.trim().trim_end_matches(['。', '！', '!', '？', '?']) {
            "太长了" | "说短点" | "简短点" | "说重点" | "能简短点吗" => {
                detail.observe("回答简短些")
            }
            "太简略了" | "展开说说" | "详细点" | "再详细一点" | "能展开说说吗" => {
                detail.observe("回答详细些")
            }
            "举个例子" | "能举个例子吗" | "给个例子" => {
                examples.observe("解释时配个例子")
            }
            "不用举例" | "不用举例了" | "别举例了" => examples.observe("少举例"),
            _ => {}
        }
        for part in text
            .split(['。', '！', '!', '；', ';', '\n'])
            .rev()
            .map(str::trim)
        {
            match part {
                "以后回复简短些" | "以后简短回答" | "以后简洁一点" => {
                    length.get_or_insert("简短回答");
                }
                "以后回复详细些" | "以后详细回答" | "以后详细一点" => {
                    length.get_or_insert("详细回答");
                }
                "取消回复长度偏好" => {
                    length.get_or_insert("");
                }
                "以后先说结论" | "以后先给结论" => {
                    order.get_or_insert("结论在前");
                }
                "以后先说原因" => {
                    order.get_or_insert("原因在前");
                }
                "取消回答顺序偏好" => {
                    order.get_or_insert("");
                }
                "以后解释时举例" => {
                    example_setting.get_or_insert("解释时配个例子");
                }
                "以后不用举例" => {
                    example_setting.get_or_insert("少举例");
                }
                "取消举例偏好" => {
                    example_setting.get_or_insert("");
                }
                "取消称呼偏好" | "以后不用昵称" => {
                    name.get_or_insert(String::new());
                }
                _ if name.is_none() => {
                    if let Some(value) = part
                        .strip_prefix("以后叫我")
                        .or_else(|| part.strip_prefix("以后请叫我"))
                    {
                        let value = value.trim();
                        if (1..=12).contains(&value.chars().count())
                            && value.chars().all(char::is_alphanumeric)
                        {
                            name = Some(format!("称呼：{value}"));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    [
        name,
        length.map(String::from).or_else(|| detail.preference()),
        order.map(String::from),
        example_setting
            .map(String::from)
            .or_else(|| examples.preference()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect()
}

// Recompute from visible pairs: a failed send, a hidden answer or a policy
// change must not leave an independent record of a shared experience.
fn relationship(
    db: &Connection,
    s: &Session<'_>,
    who: &str,
    current: Option<&str>,
) -> ChatResult<Value> {
    let mut stmt = db.prepare(
        "SELECT x.day,substr(u.text,1,512) FROM messages u JOIN memory_sources x ON x.message_id=u.id
         JOIN messages a ON a.session_id=u.session_id AND a.seq=u.seq+1 AND a.turn_id=u.turn_id
         WHERE u.session_id=?1 AND x.session_id=?1 AND x.persona=?2 AND u.persona_id=?2 AND x.person=?3
         AND u.persona_revision=CAST(?4 AS TEXT) AND a.persona_revision=u.persona_revision
         AND a.persona_id=u.persona_id AND a.sender IS u.sender AND u.turn_id IS NOT ?5
         AND u.role='user' AND a.role='assistant' AND u.type='message' AND a.type='message'
         AND u.transient=0 AND a.transient=0 AND u.excluded=0 AND a.excluded=0
         AND u.memory_origin!='unknown' AND a.memory_origin!='unknown'
         AND u.text NOT LIKE '[定时计划，非用户实时发言]%'
         ORDER BY u.seq DESC LIMIT 256",
    )?;
    let mut rows = stmt.query(params![s.id, s.persona, who, s.revision, current])?;
    let mut days = std::collections::BTreeSet::new();
    let mut turns = 0;
    let mut first_day = std::collections::HashMap::<String, String>::new();
    let mut recurring = Vec::<String>::new();
    while let Some(row) = rows.next()? {
        let day = string(row, 0)?;
        days.insert(day.clone());
        turns += 1;
        if recurring.len() >= 3 {
            continue;
        }
        let text = string(row, 1)?;
        for rest in text.split('《').skip(1) {
            let Some((title, _)) = rest.split_once('》') else {
                continue;
            };
            let title = title.trim();
            if !(2..=24).contains(&title.chars().count())
                || !title
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '·' | '-' | '：'))
                || !title.chars().any(char::is_alphabetic)
            {
                continue;
            }
            let seen = first_day
                .entry(title.to_owned())
                .or_insert_with(|| day.clone());
            if *seen != day && !recurring.iter().any(|t| t == title) {
                recurring.push(title.to_owned());
                if recurring.len() == 3 {
                    break;
                }
            }
        }
    }
    if turns == 0 {
        return Ok(Value::Null);
    }
    let mut result = json!({"turns":turns,"days":days.len(),"last":days.last()});
    if !recurring.is_empty() {
        result["recurring_titles"] = json!(recurring);
    }
    Ok(result)
}

pub(super) fn local_image_memory(db: &Connection, sid: &str) -> ChatResult<bool> {
    Ok(!sid.starts_with("onebot:") && policy(db)?["enabled"] == true)
}

pub(super) fn channel_image_memory(db: &Connection, sid: &str, sender: &str) -> ChatResult<bool> {
    let cfg = policy(db)?;
    Ok(sid.starts_with("onebot:")
        && cfg["enabled"] == true
        && person(sid, Some(sender), &cfg, "native").is_some())
}

// Read only archived text, never reopen or retransmit the old image.
fn image_memory(
    db: &Connection,
    s: &Session<'_>,
    who: &str,
    req: &Value,
) -> ChatResult<Option<String>> {
    let query = req["query"].as_str().unwrap_or_default();
    if !retrieval::explicit(req)
        || !["图片", "照片", "截图", "张图", "的图", "表情包"]
            .iter()
            .any(|word| query.contains(word))
    {
        return Ok(None);
    }
    let terms = retrieval::image_terms(query);
    let mut stmt = db.prepare(
        "SELECT x.day,substr(a.text,1,4096),substr(u.text,1,1024),coalesce(u.image_description,'') FROM messages u
         JOIN memory_sources x ON x.message_id=u.id
         JOIN messages a ON a.session_id=u.session_id AND a.seq=u.seq+1 AND a.turn_id=u.turn_id
         WHERE u.session_id=?1 AND x.session_id=?1 AND u.persona_id=?2 AND x.persona=?2 AND x.person=?3
         AND u.has_image=1 AND u.role='user' AND a.role='assistant' AND a.type='message'
         AND u.persona_revision=CAST(?4 AS TEXT) AND a.persona_id=u.persona_id AND a.persona_revision=u.persona_revision
         AND a.sender IS u.sender AND u.turn_id IS NOT ?5 AND a.text IS NOT NULL
         AND u.excluded=0 AND u.transient=0 AND a.excluded=0 AND a.transient=0
         AND u.memory_origin!='unknown' AND a.memory_origin!='unknown'
         ORDER BY u.seq DESC LIMIT 128",
    )?;
    let mut rows = stmt.query(params![
        s.id,
        s.persona,
        who,
        s.revision,
        req["current_turn"].as_str()
    ])?;
    let mut best = None;
    let mut best_score = 0;
    while let Some(row) = rows.next()? {
        let body = string(row, 1)?;
        let text = body.split("[[").next().unwrap_or_default().trim();
        let input = string(row, 2)?;
        let caption = input.split("[[").next().unwrap_or_default().trim();
        let description = string(row, 3)?;
        let description = description.split("[[").next().unwrap_or_default().trim();
        if text.is_empty() && description.is_empty() {
            continue;
        }
        let caption_lower = caption.to_ascii_lowercase();
        let answer_lower = text.to_ascii_lowercase();
        let description_lower = description.to_ascii_lowercase();
        let caption_terms: Vec<_> = terms
            .iter()
            .filter(|term| caption_lower.contains(term.as_str()))
            .cloned()
            .collect();
        let answer_terms: Vec<_> = terms
            .iter()
            .filter(|term| answer_lower.contains(term.as_str()))
            .cloned()
            .collect();
        let description_terms: Vec<_> = terms
            .iter()
            .filter(|term| description_lower.contains(term.as_str()))
            .cloned()
            .collect();
        let score = terms
            .iter()
            .filter(|term| {
                caption_terms.contains(term)
                    || answer_terms.contains(term)
                    || description_terms.contains(term)
            })
            .count();
        // Rows arrive newest first. Never substitute an unrelated recent image.
        if !terms.is_empty() && score <= best_score {
            continue;
        }
        best_score = score;
        let day = string(row, 0)?;
        let excerpt = retrieval::snippet(text, &answer_terms);
        let mut note = format!("[{day} 图片对话节选，未重看原图，可能有误]");
        if !caption_terms.is_empty() {
            note.push_str(&format!(
                "\n用户说明：{}",
                retrieval::snippet(caption, &caption_terms)
            ));
        }
        if !description.is_empty() {
            note.push_str(&format!(
                "\n当时的识图描述：{}",
                retrieval::snippet(description, &description_terms)
            ));
        }
        if !text.is_empty() {
            note.push_str(&format!("\n助手答复：{excerpt}"));
        }
        best = Some(note);
        if score == terms.len() {
            break;
        }
    }
    Ok(best)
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
            if local || (s.id.starts_with("onebot:") && sender == Some(who)) {
                result["describe_images"] = json!(true);
                let peer = owner_peer(s.id, &cfg, req);
                let sources = statements(db, s, who, req["current_turn"].as_str(), peer)?;
                result["interaction"] = json!(interaction(&sources));
                if peer.is_some() {
                    result["owner_memories"] = json!(owner_memories(&sources, req)?);
                }
                result["relationship"] = relationship(db, s, who, req["current_turn"].as_str())?;
                if let Some(note) = image_memory(db, s, who, req)? {
                    result["image_memory"] = json!(note);
                }
            }
            result["daily"] = summaries(db, s, Some(who), true)?;
        }
    }
    Ok(result)
}
