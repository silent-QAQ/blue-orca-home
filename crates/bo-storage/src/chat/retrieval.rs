use super::*;

fn han(c: char) -> bool {
    matches!(c as u32,0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

// unicode61 treats adjacent Han characters as one token. Insert bigrams for
// inner phrase matches, plus single characters for one-character searches.
fn tokenize(body: &str, _indexing: bool, mut emit: impl FnMut(&str)) {
    let mut chars = body.char_indices().peekable();
    let mut prev = None;
    while let Some((start, ch)) = chars.next() {
        if han(ch) {
            let end = start + ch.len_utf8();
            if let Some(left) = prev {
                emit(&body[left..end]);
            }
            // Indexes and queries both carry single Han characters so a short
            // query such as "湖" can match a longer phrase like "大明湖".
            emit(&body[start..end]);
            prev = Some(start);
        } else {
            prev = None;
            if ch.is_alphanumeric() {
                while chars
                    .peek()
                    .is_some_and(|(_, c)| c.is_alphanumeric() && !han(*c))
                {
                    chars.next();
                }
                let end = chars.peek().map_or(body.len(), |(i, _)| *i);
                emit(&body[start..end]);
            }
        }
    }
}

pub(super) fn index_pending(db: &Connection, id: &str) -> ChatResult<()> {
    // Fetch one row at a time so imports never require the full archive in RAM.
    let mut next = db.prepare(
        "SELECT m.id,m.text,m.type FROM chat_unindexed u JOIN messages m ON m.id=u.message_id
        WHERE u.session_id=? LIMIT 1",
    )?;
    let mut insert =
        db.prepare("INSERT INTO messages_fts(session_id,message_id,body) VALUES(?,?,?)")?;
    let mut finish = db.prepare("DELETE FROM chat_unindexed WHERE message_id=?")?;
    while let Some((message, body, kind)) = next
        .query_row([id], |r| {
            Ok((string(r, 0)?, r.get::<_, Option<String>>(1)?, string(r, 2)?))
        })
        .optional()?
    {
        if let Some(body) = body.filter(|_| kind == "message") {
            let mut indexed = String::with_capacity(body.len());
            tokenize(&body, true, |term| {
                indexed.push_str(term);
                indexed.push(' ');
            });
            insert.execute([id, &message, &indexed])?;
        }
        finish.execute([message])?;
    }
    Ok(())
}

pub(super) fn pin(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    let seq = req["seq"].as_i64().ok_or(INVALID)?;
    let pinned = req["pinned"].as_bool().ok_or(INVALID)?;
    if db.execute("UPDATE messages SET pinned=?1 WHERE session_id=?2 AND seq=?3 AND (?4 IS NULL OR persona_id=?4)
        AND type='message' AND excluded=0 AND transient=0",params![pinned,s.id,seq,s.filter()])?==0 {
        return Err(Input("消息不存在或不可见"));
    }
    Ok(json!({"ok":true}))
}

pub(super) fn image_terms(query: &str) -> Vec<String> {
    let mut topic = query
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    // Remove image nouns before classifiers: stripping 那张 first leaves 图 as a false topic.
    for phrase in [
        "还记得",
        "记得",
        "之前",
        "以前",
        "上次",
        "最近",
        "最后",
        "图片",
        "照片",
        "截图",
        "表情包",
        "那张图",
        "这张图",
        "一张图",
        "张图",
        "的图",
        "那张",
        "这张",
        "一张",
        "发给你",
        "我发",
        "看过",
        "是什么",
        "什么",
        "怎么样",
        "怎么说",
        "当时",
        "里面",
        "remember",
        "last time",
    ] {
        topic = topic.replace(phrase, " ");
    }
    let mut terms = Vec::new();
    for word in topic.split(|c: char| !c.is_alphanumeric() || "的了吗呢我你还是在有".contains(c))
    {
        if word == "里" || word.is_empty() {
            continue;
        }
        tokenize(word, false, |term| {
            if terms.len() < 32
                && (term.chars().count() > 1 || word.trim() == term)
                && !terms.iter().any(|v| v == term)
            {
                terms.push(term.to_owned());
            }
        });
    }
    terms
}

pub(super) fn snippet(body: &str, terms: &[String]) -> String {
    let normalized = body.to_ascii_lowercase();
    let start = terms
        .iter()
        .filter_map(|q| normalized.find(q))
        .min()
        .unwrap_or(0);
    let left = body[..start]
        .char_indices()
        .rev()
        .nth(99)
        .map_or(0, |(i, _)| i);
    let right = body[start..]
        .char_indices()
        .nth(102)
        .map_or(body.len(), |(i, _)| start + i);
    body[left..right].to_owned()
}

fn freshness(days: f64, pinned: bool, explicit: bool) -> f64 {
    if pinned || explicit {
        1.0
    } else {
        (-days.max(0.0) / 30.0).exp2()
    }
}

fn token_cost(body: &str) -> usize {
    let ascii = body.bytes().filter(u8::is_ascii).count();
    ascii.div_ceil(4) + body.chars().count() - ascii
}

pub(super) fn study_notes(
    db: &Connection,
    s: &Session<'_>,
    req: &Value,
    matches_only: bool,
) -> ChatResult<Vec<String>> {
    if !s.id.starts_with("agent:") || req["external"] == true || req["recall_tokens"] == 0 {
        return Ok(Vec::new());
    }
    let query: String = req["query"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(512)
        .collect();
    let single = query.trim().chars().count() == 1;
    let mut terms = Vec::new();
    tokenize(&query, false, |term| {
        let word = term.to_ascii_lowercase();
        if terms.len() < 32 && (single || word.chars().count() > 1) && !terms.contains(&word) {
            terms.push(word);
        }
    });
    let mut stmt = db.prepare(
        "SELECT n.created,n.sources,n.body,n.sid=?1 AS local
        FROM study_notes n JOIN sessions origin ON origin.id=n.sid
        WHERE n.persona=?2 AND (n.sid=?1 OR (?4 AND n.sid LIKE 'agent:%'
        AND origin.deleted_at IS NULL AND origin.current_persona_id=?2
        AND origin.study_share_revision=?3))
        ORDER BY n.rowid DESC",
    )?;
    let mut rows = stmt.query(params![s.id, s.persona, s.revision, !terms.is_empty()])?;
    let mut best = Vec::new();
    while let Some(row) = rows.next()? {
        let body = string(row, 2)?;
        let lower = body.to_ascii_lowercase();
        let score = terms
            .iter()
            .filter(|term| lower.contains(term.as_str()))
            .count();
        if score == 0 && (matches_only || !row.get::<_, bool>(3)?) {
            continue;
        }
        let pos = best.partition_point(|(n, _, _, _)| *n >= score);
        if pos < 5 {
            let excerpt = snippet(&body, &terms);
            let source = string(row, 1)?;
            if best
                .iter()
                .any(|(_, _, url, text)| url == &source && text == &excerpt)
            {
                continue;
            }
            best.insert(pos, (score, string(row, 0)?, source, excerpt));
            best.truncate(5);
        }
        if best.len() == 5 && best[4].0 == terms.len() {
            break;
        }
    }
    Ok(best
        .into_iter()
        .map(|(_, time, url, text)| format!("{time} UTC {url}\n{text}"))
        .collect())
}

pub(super) fn recall_tool(db: &Connection, s: &Session<'_>, req: &Value) -> ChatResult<Value> {
    let budget = number(req, "recall_tokens", 800, 0, 4000)?
        .min(number(req, "total_tokens", 12_000, 0, i64::MAX)? / 3) as usize;
    let mut output = json!({"ok":true,"facts":[],"matches":[],"study_notes":[]});
    if budget == 0 {
        return Ok(output);
    }
    let keyword = text(req, "query", 2048)?.to_lowercase();
    let mut count = 0;
    // Count the serialized metadata as well as excerpts, across both arrays.
    let mut add = |key: &str, item: Value| -> ChatResult<bool> {
        output[key].as_array_mut().ok_or(INVALID)?.push(item);
        if token_cost(&output.to_string()) + 4 > budget {
            output[key].as_array_mut().ok_or(INVALID)?.pop();
        } else {
            count += 1;
        }
        Ok(count == 6)
    };
    for body in facts::for_context(db, s, req)? {
        if body.to_lowercase().contains(&keyword) && add("facts", Value::String(body))? {
            return Ok(output);
        }
    }
    for note in study_notes(db, s, req, true)? {
        if add("study_notes", Value::String(note))? {
            return Ok(output);
        }
    }
    let hits = search(db, s, req, true)?;
    for item in hits.as_array().ok_or(INVALID)? {
        if add("matches", item.clone())? {
            break;
        }
    }
    Ok(output)
}

pub(super) fn explicit(req: &Value) -> bool {
    let query = req["query"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "以前",
        "记得",
        "之前",
        "上次",
        "历史",
        "曾经",
        "过去",
        "原话",
        "当时",
        "remember",
        "last time",
    ]
    .iter()
    .any(|t| query.contains(t))
}

pub(super) fn search(
    db: &Connection,
    s: &Session<'_>,
    req: &Value,
    recall: bool,
) -> ChatResult<Value> {
    let query = req["query"].as_str().ok_or(INVALID)?;
    let mut budget = number(req, "recall_tokens", 800, 0, 4000)?
        .min(number(req, "total_tokens", 12_000, 0, i64::MAX)? / 3) as usize;
    let limit = if recall {
        6
    } else {
        number(req, "limit", 25, 1, 100)? as usize
    };
    let offset = if recall {
        0
    } else {
        number(req, "offset", 0, 0, 10_000)? as usize
    };
    if recall && budget == 0 {
        return Ok(json!([]));
    }
    let mut terms = Vec::new();
    let end = query
        .char_indices()
        .nth(512)
        .map_or(query.len(), |(i, _)| i);
    tokenize(&query[..end], false, |term| {
        let term = term.to_ascii_lowercase();
        if terms.len() < 32 && !terms.contains(&term) {
            terms.push(term);
        }
    });
    if terms.is_empty() {
        return Ok(json!([]));
    }
    let matcher = terms
        .iter()
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(if recall { " OR " } else { " AND " });
    let explicit = explicit(req);
    let who = if s.id.starts_with("onebot:") {
        req["sender_qq"].as_str()
    } else {
        None
    };
    index_pending(db, s.id)?;
    // FTS5 BM25 incorporates term frequency and inverse document frequency.
    // Apply decay after filtering by session and persona, before pagination.
    let mut stmt=db.prepare("SELECT m.seq,m.role,m.text,m.id,m.ts,m.pinned,coalesce(julianday('now')-julianday(m.ts),0),
        -bm25(messages_fts) FROM messages_fts JOIN messages m ON messages_fts.message_id=m.id
        WHERE messages_fts MATCH ?1 AND messages_fts.session_id=?2 AND m.session_id=?2
        AND (?3 IS NULL OR m.persona_id=?3) AND m.type='message' AND m.role IN ('user','assistant')
        AND m.text IS NOT NULL AND m.transient=0 AND m.excluded=0
        AND (?6=0 OR (m.memory_origin IN ('native','app') AND (?7 IS NULL OR m.turn_id IS NOT ?7)
            AND (?8 IS NULL OR (m.persona_id=?5 AND (m.sender=?8 OR
                (m.sender IS NULL AND m.session_id LIKE 'onebot:%:private:' || ?8))))))
        AND (?4=0 OR m.pinned=1 OR NOT EXISTS(SELECT 1 FROM daily_memory dm WHERE dm.session_id=m.session_id
            AND dm.persona=m.persona_id AND dm.person='app' AND dm.day=date(m.ts,'localtime') AND dm.compressed=1))
        AND (?4=0 OR NOT EXISTS(SELECT 1 FROM diary_sources ds JOIN diaries d ON ds.diary_id=d.id
            WHERE ds.message_id=m.id AND d.valid=1 AND d.session_id=?2 AND d.persona_id=?5))")?;
    let mut cursor = stmt.query(params![
        matcher,
        s.id,
        s.filter(),
        recall && !explicit,
        s.persona,
        recall,
        req["current_turn"].as_str(),
        who
    ])?;
    let mut ranked: Vec<(f64, i64, Value)> = Vec::new();
    let keep = offset + limit;
    while let Some(row) = cursor.next()? {
        let seq: i64 = row.get(0)?;
        let pinned: bool = row.get(5)?;
        let score = row.get::<_, f64>(7)? * freshness(row.get(6)?, pinned, explicit);
        let pos =
            ranked.partition_point(|(other, n, _)| *other > score || (*other == score && *n > seq));
        if pos >= keep {
            continue;
        }
        let excerpt = snippet(&string(row, 2)?, &terms);
        let result = json!({"seq":seq,"role":string(row,1)?,"text":excerpt,"id":string(row,3)?,
            "ts":string(row,4)?,"pinned":pinned,"session_id":s.id});
        ranked.insert(pos, (score, seq, result));
        ranked.truncate(keep);
    }
    let mut results = Vec::new();
    for (_, seq, hit) in ranked.into_iter().skip(offset) {
        if recall {
            let item = format!(
                "[消息 #{} {}] {}",
                seq,
                hit["role"].as_str().unwrap_or_default(),
                hit["text"].as_str().unwrap_or_default()
            );
            let cost = token_cost(&item) + 10;
            if cost <= budget {
                results.push(json!({"seq":seq,"role":hit["role"],"id":hit["id"],"text":item}));
                budget -= cost;
            }
        } else {
            results.push(hit);
        }
    }
    Ok(Value::Array(results))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thirty_day_half_life_and_exemptions() {
        assert_eq!(freshness(30.0, false, false), 0.5);
        assert_eq!(freshness(60.0, false, false), 0.25);
        assert_eq!(freshness(90.0, true, false), 1.0);
        assert_eq!(freshness(90.0, false, true), 1.0);
    }
}
