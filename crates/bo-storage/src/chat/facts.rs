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
    result.extend(local_facts(db, s)?);
    Ok(result)
}

fn local_facts(db: &Connection, s: &Session<'_>) -> ChatResult<Vec<String>> {
    let mut result = Vec::new();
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

pub(super) fn for_prompt(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Vec<String>> {
    if req["query"]
        .as_str()
        .is_some_and(|query| !query.trim().is_empty())
    {
        return recall(db, s, req);
    }
    for_context(db, s, req)
}

// Build a small, read-only graph from the facts already visible in this session.
// Broad terms cannot link facts, and inferred neighbors never become new seeds.
fn related(lines: Vec<String>, query: &str) -> Vec<String> {
    use std::collections::{BTreeSet, HashMap};
    let query_terms = retrieval::image_terms(query);
    if query_terms.is_empty() {
        return Vec::new();
    }
    let terms: Vec<BTreeSet<String>> = lines
        .iter()
        .map(|line| retrieval::image_terms(line).into_iter().collect())
        .collect();
    let mut frequency = HashMap::new();
    for keys in &terms {
        for key in keys {
            *frequency.entry(key).or_insert(0usize) += 1;
        }
    }
    let mut direct: Vec<_> = terms
        .iter()
        .enumerate()
        .filter_map(|(i, keys)| {
            let score: usize = query_terms
                .iter()
                .filter(|term| keys.contains(*term))
                .map(|term| 16 / frequency[term].clamp(1, 16))
                .sum();
            (score > 0).then_some((std::cmp::Reverse(score), i))
        })
        .collect();
    direct.sort_unstable();
    let mut selected: Vec<_> = direct.iter().take(6).map(|&(_, i)| i).collect();
    let mut neighbors = Vec::new();
    for &(_, seed) in direct.iter().take(3) {
        for (i, keys) in terms.iter().enumerate() {
            if i == seed || selected.contains(&i) {
                continue;
            }
            let strength = keys
                .intersection(&terms[seed])
                .filter(|key| (2..=12).contains(&frequency[*key]))
                .count();
            if strength >= 2 {
                neighbors.push((std::cmp::Reverse(strength), i));
            }
        }
    }
    neighbors.sort_unstable();
    let direct_count = selected.len();
    for (_, i) in neighbors {
        if selected.len() >= 6 || selected.len() >= direct_count + 2 {
            break;
        }
        if !selected.contains(&i) {
            selected.push(i);
        }
    }
    selected.into_iter().map(|i| lines[i].clone()).collect()
}

pub(super) fn recall(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Vec<String>> {
    if req["external"] == true || s.id.starts_with("onebot:") {
        return Ok(Vec::new());
    }
    let Some(query) = req["query"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let budget = number(req, "recall_tokens", 800, 0, 4000)?
        .min(number(req, "total_tokens", 12_000, 0, i64::MAX)? / 3) as usize;
    if budget == 0 {
        return Ok(Vec::new());
    }
    let lines = for_context(db, s, req)?
        .iter()
        .flat_map(|body| body.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.chars().take(512).collect::<String>())
        .take(1000)
        .collect();
    let mut remaining = budget;
    Ok(related(lines, query)
        .into_iter()
        .filter(|line| {
            let cost = retrieval::token_cost(line) + 10;
            if cost > remaining {
                return false;
            }
            remaining -= cost;
            true
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::related;

    #[test]
    fn associates_only_once_and_requires_a_direct_match() {
        let lines = || {
            [
                "喜欢爵士乐，周末去蓝鲸书店。",
                "蓝鲸书店的常客推荐了桂花茶。",
                "桂花茶要用温水冲泡。",
                "晚安。",
            ]
            .map(str::to_owned)
            .to_vec()
        };
        assert_eq!(
            related(lines(), "爵士乐"),
            [
                "喜欢爵士乐，周末去蓝鲸书店。",
                "蓝鲸书店的常客推荐了桂花茶。",
            ]
        );
        assert!(related(lines(), "棒球").is_empty());
    }
}
