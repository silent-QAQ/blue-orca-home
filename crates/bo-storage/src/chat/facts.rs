use super::*;

const CONFLICT: Failure = Input("事实已变更或不可用，请刷新后重试");

// Ordered snapshot for a whole-session edit. Shared facts are never targets.
pub(super) fn versions(db: &Connection, s: &Session<'_>) -> ChatResult<Value> {
    Ok(Value::Array(rows(
        db,
        "SELECT id, revision FROM facts WHERE session_id=? ORDER BY rowid",
        [s.id],
        |r| Ok(json!({"id":string(r,0)?,"revision":r.get::<_,i64>(1)?})),
    )?))
}

pub(super) fn command(
    db: &Connection,
    s: &Session<'_>,
    req: &Value,
    op: &str,
) -> ChatResult<Value> {
    if op == "facts" {
        return Ok(Value::Array(rows(
            db,
            "SELECT id,text,revision,session_id IS NULL FROM facts
            WHERE session_id IS NULL OR session_id=? ORDER BY session_id IS NULL DESC,rowid",
            [s.id],
            |r| {
                Ok(
                    json!({"id":string(r,0)?,"text":string(r,1)?,"revision":r.get::<_,i64>(2)?,"shared":r.get::<_,bool>(3)?}),
                )
            },
        )?));
    }
    if op == "fact_history" {
        return Ok(Value::Array(rows(db,"SELECT text,revision,updated_at FROM fact_history
            WHERE fact_id=? AND (session_id IS NULL OR session_id=?) ORDER BY revision DESC LIMIT 20",
            [token(req,"id")?,s.id],|r|Ok(json!({"text":string(r,0)?,"revision":r.get::<_,i64>(1)?,"updated_at":string(r,2)?})))?));
    }
    if op == "edit_facts" {
        // The caller holds an IMMEDIATE transaction. Retain the oldest identity
        // on replacement so its revision history stays visible in the editor.
        let body = req["text"].as_str().ok_or(INVALID)?;
        if body.chars().count() > 100
            || body.contains('\0')
            || (!body.is_empty() && body.trim().is_empty())
        {
            return Err(INVALID);
        }
        token(req, "turn_id")?;
        check_tool_access(db, s, req)?;
        let snapshot = versions(db, s)?;
        if snapshot != req["fact_versions"] {
            return Err(CONFLICT);
        }
        let mut write = req.clone();
        write["shared"] = json!(false);
        write["id"] = snapshot[0]["id"].clone();
        write["revision"] = snapshot[0]["revision"].clone();
        if let Some(first) = write["id"].as_str() {
            db.execute(
                "DELETE FROM facts WHERE session_id=? AND id<>?",
                [s.id, first],
            )?;
        } else if body.is_empty() {
            return Err(Input("当前会话没有可清空的独立事实"));
        }
        // Validate against the reduced set inside this transaction. Any failure
        // rolls back all deletions, version history and the turn reservation.
        write["fact_versions"] = versions(db, s)?;
        return command(
            db,
            s,
            &write,
            if body.is_empty() {
                "delete_fact"
            } else {
                "put_fact"
            },
        );
    }
    let create = op == "put_fact" && req["id"].is_null();
    let (id, revision, shared) = if create {
        number(req, "revision", 0, 0, 0)?;
        (new_id(db)?, 0, req["shared"].as_bool().ok_or(INVALID)?)
    } else {
        let id = token(req, "id")?;
        let revision = req["revision"]
            .as_i64()
            .filter(|n| (1..i64::MAX).contains(n))
            .ok_or(CONFLICT)?;
        let shared = db
            .query_row(
                "SELECT session_id IS NULL FROM facts WHERE id=? AND revision=?
            AND (session_id IS NULL OR session_id=?)",
                params![id, revision, s.id],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .ok_or(CONFLICT)?;
        if op == "put_fact" && req["shared"].as_bool() != Some(shared) {
            return Err(Input("不能直接更改事实的共享范围"));
        }
        (id.to_owned(), revision, shared)
    };
    // Tool writes reserve the entire turn, including edits and deletions. Any
    // later error rolls this reservation back along with the attempted edit.
    if !req["turn_id"].is_null() {
        if shared {
            return Err(Input("工具只能修改当前会话的独立事实"));
        }
        // Check the grant inside the same IMMEDIATE transaction as the write.
        check_tool_access(db, s, req)?;
        if versions(db, s)? != req["fact_versions"] {
            return Err(CONFLICT);
        }
        if db.execute(
            "INSERT INTO fact_writes(session_id,turn_id,fact_id,operation) VALUES(?,?,?,?)
            ON CONFLICT(session_id,turn_id) DO NOTHING",
            [s.id, token(req, "turn_id")?, &id, op],
        )? == 0
        {
            return Err(Input("本轮已成功写入过一次事实"));
        }
    }
    if op == "delete_fact" {
        if db.execute(
            "DELETE FROM facts WHERE id=? AND revision=?",
            params![id, revision],
        )? == 0
        {
            return Err(CONFLICT);
        }
        return Ok(json!({"ok":true}));
    }
    let body = text(req, "text", 65_536)?;
    if !shared {
        let used: i64 = db.query_row(
            "SELECT coalesce(sum(length(text)),0) FROM facts WHERE session_id=? AND id<>?",
            [s.id, &id],
            |r| r.get(0),
        )?;
        if used + body.chars().count() as i64 > 100 {
            return Err(Input("本会话的独立事实合计不能超过 100 个字符"));
        }
    }
    if create {
        db.execute(
            "INSERT INTO facts(id,session_id,text) VALUES(?,?,?)",
            params![id, (!shared).then_some(s.id), body],
        )?;
    } else {
        if db.execute("UPDATE facts SET text=?,revision=revision+1,updated_at=CURRENT_TIMESTAMP WHERE id=? AND revision=?",params![body,id,revision])? == 0 {
            return Err(CONFLICT);
        }
    }
    Ok(json!({"id":id,"revision":revision+1}))
}

pub(super) fn for_context(
    db: &Connection,
    s: &Session<'_>,
    req: &Value,
) -> ChatResult<Vec<String>> {
    let mut remaining = number(req, "facts_max_lines", 100, 0, 1000)? as usize;
    let mut result = Vec::new();
    let mut shared =
        db.prepare("SELECT text FROM facts WHERE session_id IS NULL ORDER BY rowid LIMIT ?")?;
    let mut cur = shared.query([remaining as i64])?;
    while remaining > 0 {
        let Some(row) = cur.next()? else { break };
        let body = string(row, 0)?;
        let lines = body.lines().take(remaining).collect::<Vec<_>>();
        remaining -= lines.len();
        let clipped = lines.join("\n");
        if !clipped.trim().is_empty() {
            result.push(clipped);
        }
    }
    // The independent 100-code-point quota does not consume the shared line budget.
    let mut local = db.prepare(
        "SELECT text FROM facts WHERE session_id=?1 AND
        (id NOT LIKE 'legacy-fact-%' OR NOT EXISTS(SELECT 1 FROM messages
         WHERE session_id=?1 AND memory_origin IN ('qq','unknown'))) ORDER BY rowid",
    )?;
    for row in local.query_map([s.id], |r| string(r, 0))? {
        result.push(row?);
    }
    Ok(result)
}
