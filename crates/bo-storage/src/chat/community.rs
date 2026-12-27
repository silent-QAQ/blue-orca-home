use super::*;
use url::Url;

fn link(raw: &str) -> ChatResult<Url> {
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || url.domain().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || raw.chars().any(char::is_whitespace)
    {
        return Err(Input("请提供不含账号信息的 HTTPS 网页地址"));
    }
    Ok(url)
}

pub fn draft_preview(input: &Value) -> Result<String, String> {
    let draft = review(input).map_err(|e| e.to_string())?;
    let name = match draft["kind"].as_str() {
        Some("qzone_diary") => "QQ 空间日记",
        Some("qzone_reply") => "QQ 空间回复",
        Some("heybox_post") => "小黑盒帖子",
        Some("heybox_comment") => "小黑盒评论",
        Some("bili_comment") => "B 站评论",
        _ => return Err(INVALID.to_string()),
    };
    let field = |k: &str| draft[k].as_str().filter(|s| !s.is_empty()).unwrap_or("无");
    let issues = draft["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("；");
    let check = if issues.is_empty() {
        "内容及依据仍需人工核对"
    } else {
        &issues
    };
    Ok(format!(
        "保存本地草稿？不会发布。\n类型：{name}\n目标：{}\n选题：{}\n角度：{}\n来源：{}\n自检：{check}\n正文：\n{}",
        field("target"),
        field("topic"),
        field("angle"),
        field("source"),
        field("body")
    ))
}

fn review(input: &Value) -> ChatResult<Value> {
    let kind = token(input, "kind")?;
    let topic = label(input, "topic", 100)?;
    let angle = label(input, "angle", 200)?;
    let body = text(input, "body", 16000)?.trim();
    let target = input["target"].as_str().ok_or(INVALID)?.trim();
    let source = input["source"].as_str().ok_or(INVALID)?.trim();
    if target.len() > 2048 || source.len() > 2048 || body.chars().count() > 4000 {
        return Err(Input("正文限 4000 字，地址限 2048 字节"));
    }
    if !source.is_empty() {
        link(source)?;
    }
    let platform = match kind {
        "qzone_diary" | "heybox_post" if target.is_empty() => None,
        "qzone_reply" => Some("qzone.qq.com"),
        "heybox_comment" => Some("xiaoheihe.cn"),
        "bili_comment" => Some("bilibili.com"),
        _ => return Err(Input("类型不支持，日记和新帖的目标应留空")),
    };
    if let Some(domain) = platform {
        let url = link(target)?;
        let host = url.domain().ok_or(INVALID)?;
        if !(host == domain || host.ends_with(&format!(".{domain}")))
            || url.path().trim_matches('/').is_empty()
            || (kind == "bili_comment" && !url.path().starts_with("/video/"))
        {
            return Err(Input("请填写对应平台的具体内容链接"));
        }
        if body.chars().count() > 500 {
            return Err(Input("评论草稿限 500 字"));
        }
    }
    let mut issues = Vec::new();
    let normalized = |value: &str| {
        value
            .trim_end_matches(|c: char| c.is_whitespace() || "。！？.!?".contains(c))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let (topic_key, angle_key, body_key) = (normalized(topic), normalized(angle), normalized(body));
    if [&topic_key, &angle_key, &body_key]
        .iter()
        .any(|key| key.is_empty())
    {
        issues.push("选题、角度和正文需要包含有效内容");
    } else if topic_key == angle_key || angle_key == body_key || topic_key == body_key {
        issues.push("选题、角度和正文需要区分");
    }
    let numeric = [body, topic, angle].iter().any(|v| {
        let mut chars = v.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_numeric()
                || ("零一二三四五六七八九十百千万亿两".contains(c)
                    && chars.peek().is_some_and(|n| {
                        "零一二三四五六七八九十百千万亿年月日时分秒元人次倍成折％%".contains(*n)
                    }))
            {
                return true;
            }
        }
        false
    });
    if numeric && source.is_empty() {
        issues.push("含疑似数字，请补充来源或改写");
    }
    Ok(
        json!({"kind":kind,"topic":topic,"angle":angle,"body":body,"target":target,
        "source":source,"numeric":numeric,"issues":issues}),
    )
}

// A dispatch outlives its reservation transaction. Keep manual reconciliation
// unavailable until the adapter returns, without holding SQLite during I/O.
// Process exit clears the guard but leaves the durable unknown state intact.
// Keep lock files in place: unlinking one while another instance has it open
// would allow a third instance to acquire a different file for the same id.
fn dispatch_guard(dir: &Path, id: &str) -> ChatResult<std::fs::File> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!(".community-{id}.lock")))
        .map_err(|_| Input("无法创建投递锁，请检查数据目录权限"))?;
    file.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => Input("平台尚未返回，请等待投递结束后再核实"),
        std::fs::TryLockError::Error(_) => Input("无法锁定草稿，请检查文件系统支持"),
    })?;
    Ok(file)
}

pub(super) fn command(dir: &Path, db: &Connection, req: &Value, op: &str) -> ChatResult<Value> {
    let s = Session::load(db, token(req, "session_id")?)?;
    if !s.id.starts_with("agent:") {
        return Err(INVALID);
    }
    let scope = params![s.id, s.persona, s.revision];
    if op == "community_drafts" {
        let mut stmt = db.prepare(
            "SELECT id,version,state,content,platform_receipt FROM community_drafts
            WHERE sid=? AND persona=? AND persona_revision=? ORDER BY rowid DESC",
        )?;
        let rows = stmt.query_map(scope, |r| {
            Ok((
                string(r, 0)?,
                r.get::<_, i64>(1)?,
                string(r, 2)?,
                string(r, 3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (id, version, state, content, receipt) = row?;
            let mut draft = review(&serde_json::from_str(&content).map_err(|_| INVALID)?)?;
            draft["id"] = json!(id);
            draft["version"] = json!(version);
            draft["state"] = json!(state);
            draft["platform_receipt"] = json!(receipt);
            result.push(draft);
        }
        return Ok(Value::Array(result));
    }
    let mut state = "draft".to_owned();
    let (id, draft) = if op == "create_community_draft" {
        check_tool_access(db, &s, req)?;
        let count:i64 = db.query_row("SELECT count(*) FROM community_drafts WHERE sid=? AND persona=? AND persona_revision=?",scope,|r|r.get(0))?;
        if count >= 24 {
            return Err(Input("草稿箱已满，请清理旧记录"));
        }
        (new_id(db)?, review(&req["draft"])?)
    } else {
        let id = token(req, "id")?;
        let version = req["version"].as_i64().ok_or(INVALID)?;
        let (old,raw) = db.query_row("SELECT state,content FROM community_drafts WHERE id=? AND sid=? AND persona=? AND persona_revision=? AND version=?",
            params![id,s.id,s.persona,s.revision,version], |r|Ok((string(r,0)?,string(r,1)?)))
            .optional()?.ok_or(Input("草稿已变化，请刷新后重新核对"))?;
        let draft = review(&serde_json::from_str(&raw).map_err(|_| INVALID)?)?;
        let action = token(req, "action")?;
        let _manual_guard = if old == "unknown" && matches!(action, "sent" | "unsent") {
            Some(dispatch_guard(dir, id)?)
        } else {
            None
        };
        match (old.as_str(), action) {
            ("draft" | "reported", "delete") => {
                db.execute("DELETE FROM community_drafts WHERE id=?", [id])?;
                return Ok(json!({"ok":true}));
            }
            ("draft", "edit") => {
                let edited = review(&req["draft"])?;
                // Deduplication may ignore query parameters, but the read target is exact.
                if edited["kind"] != draft["kind"] || edited["target"] != draft["target"] {
                    return Err(Input("不能更换草稿类型或目标，请阅读新目标后重新起草"));
                }
                return save(db, &s, id, &edited, false);
            }
            // Commit before the client touches the clipboard. A crash cannot trigger a retry.
            ("draft", "handoff") if draft["issues"] == json!([]) => {
                if draft["numeric"] == true
                    && req["numbers_reviewed_version"].as_i64() != Some(version)
                {
                    return Err(Input("请对照来源核对本版数字、单位、时间和比较基准"));
                }
                ensure_unique(db, &s, id, &draft)?;
                state = "unknown".into();
            }
            ("unknown", "sent") => state = "reported".into(),
            ("unknown", "unsent") => (),
            _ => return Err(Input("状态不允许此操作，请核对自检提示和发布结果")),
        }
        db.execute(
            "UPDATE community_drafts SET state=?,version=version+1 WHERE id=?",
            params![state, id],
        )?;
        return Ok(json!({"state":state,"body":draft["body"]}));
    };
    save(db, &s, &id, &draft, true)
}

#[derive(Debug, PartialEq)]
pub enum PublishOutcome {
    Confirmed(String),
    Rejected,
    Unknown,
}

/// Native adapters only. Reserve a user-confirmed version before any external I/O.
pub fn publish_confirmed(
    dir: &std::path::Path,
    sid: &str,
    id: &str,
    version: i64,
    reviewed: Option<i64>,
    send: impl FnOnce(&str, &str, &str, &str) -> PublishOutcome,
) -> Result<PublishOutcome, String> {
    let _guard = dispatch_guard(dir, id).map_err(|e| e.to_string())?;
    let reserve = || -> ChatResult<(String, String, String, String)> {
        let mut db = crate::open(dir)?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = json!({"session_id":sid,"id":id,"version":version,"action":"handoff",
            "numbers_reviewed_version":reviewed});
        command(dir, &tx, &request, "change_community_draft")?;
        let fields = tx.query_row("SELECT json_extract(content,'$.kind'),json_extract(content,'$.target'),
            json_extract(content,'$.body'),json_extract(content,'$.topic') FROM community_drafts WHERE id=? AND sid=?",
            params![id,sid], |r| Ok((string(r,0)?,string(r,1)?,string(r,2)?,string(r,3)?)))?;
        tx.commit()?;
        Ok(fields)
    };
    let (kind, target, body, topic) = reserve().map_err(|e| e.to_string())?;
    let outcome = send(&kind, &target, &body, &topic);
    let (state, receipt) = match &outcome {
        PublishOutcome::Confirmed(key)
            if !key.trim().is_empty() && key.len() <= 256 && !key.chars().any(char::is_control) =>
        {
            ("reported", Some(key))
        }
        PublishOutcome::Rejected => ("draft", None),
        _ => return Ok(PublishOutcome::Unknown),
    };
    // A stale callback or failed write after dispatch is never a safe retry.
    let saved = crate::open(dir).ok().and_then(|db| {
        db.execute(
            "UPDATE community_drafts SET state=?,platform_receipt=?,version=version+1
         WHERE id=? AND sid=? AND version=? AND state='unknown'",
            params![state, receipt, id, sid, version + 1],
        )
        .ok()
    });
    Ok(if saved == Some(1) {
        outcome
    } else {
        PublishOutcome::Unknown
    })
}

// Keep original links for review. Only known paths identify content without query parameters.
fn identity(raw: &str) -> String {
    let Ok(url) = link(raw) else {
        return raw.to_owned();
    };
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    match (url.domain(), parts.as_slice()) {
        (Some("www.bilibili.com" | "m.bilibili.com" | "bilibili.com"), ["video", id])
            if !id.is_empty() =>
        {
            format!("bili:{id}")
        }
        (
            Some("www.xiaoheihe.cn" | "xiaoheihe.cn" | "api.xiaoheihe.cn"),
            ["app", "bbs", "link", id] | ["bbs", "link", id],
        ) if digits(id) => format!("heybox:{id}"),
        (Some("user.qzone.qq.com"), [owner, "mood" | "blog", id])
            if digits(owner) && !id.is_empty() =>
        {
            let path = url.path().trim_end_matches('/');
            let mut parent = url
                .query_pairs()
                .filter(|(key, _)| matches!(key.as_ref(), "comment_id" | "comment_uin"))
                .collect::<Vec<_>>();
            if parent.is_empty() {
                path.to_owned()
            } else {
                parent.sort_unstable();
                let query = url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(parent)
                    .finish();
                format!("{path}?{query}")
            }
        }
        _ => url.to_string(),
    }
}

fn ensure_unique(db: &Connection, s: &Session<'_>, id: &str, draft: &Value) -> ChatResult<()> {
    let target = identity(draft["target"].as_str().ok_or(INVALID)?);
    let mut stmt = db.prepare("SELECT json_extract(content,'$.target') FROM community_drafts
        WHERE sid=? AND persona=? AND persona_revision=? AND id<>? AND json_extract(content,'$.kind')=?
        AND json_extract(content,'$.body')=?")?;
    let rows = stmt.query_map(
        params![
            s.id,
            s.persona,
            s.revision,
            id,
            draft["kind"].as_str(),
            draft["body"].as_str()
        ],
        |r| string(r, 0),
    )?;
    for row in rows {
        if identity(&row?) == target {
            return Err(Input("同一目标已有相同正文，请先核对旧记录"));
        }
    }
    Ok(())
}

fn save(db: &Connection, s: &Session<'_>, id: &str, draft: &Value, new: bool) -> ChatResult<Value> {
    ensure_unique(db, s, id, draft)?;
    if new {
        db.execute("INSERT INTO community_drafts(id,sid,persona,persona_revision,content) VALUES(?,?,?,?,?)",
            params![id,s.id,s.persona,s.revision,draft.to_string()])?;
    } else {
        db.execute(
            "UPDATE community_drafts SET content=?1,version=version+1 WHERE id=?2 AND content<>?1",
            params![draft.to_string(), id],
        )?;
    }
    Ok(
        json!({"ok":true,"id":id,"issues":draft["issues"],"status":"仅保存本地草稿，来源与数字需人工核对，未发布"}),
    )
}
#[test]
fn repeated_draft_fields_block_publication_until_corrected() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    crate::initialize(dir).unwrap();
    let call = |req: Value| crate::chat::command(dir, &req).unwrap();
    let agent = call(json!({"op":"put_session","kind":"agent","title":"测试",
        "persona_id":"default","isolated":true}));
    let sid = agent["id"].as_str().unwrap();
    let mut draft = json!({"kind":"heybox_post","target":"","source":"",
        "topic":"Deck  评测","angle":"握持体验","body":"deck 评测。"});
    let row = call(
        json!({"op":"create_community_draft","session_id":sid,"persona_id":"default",
        "persona_revision":1,"grant_revision":0,"draft":draft}),
    );
    let id = row["id"].as_str().unwrap();
    assert_eq!(row["issues"], json!(["选题、角度和正文需要区分"]));
    assert!(
        publish_confirmed(dir, sid, id, 1, None, |_, _, _, _| panic!(
            "重复内容不得投递"
        ))
        .is_err()
    );
    draft["body"] = json!("长时间握持时，厚握把更能托住掌心。");
    let edited = call(
        json!({"op":"change_community_draft","session_id":sid,"id":id,
        "version":1,"action":"edit","draft":draft}),
    );
    assert_eq!(edited["issues"], json!([]));
    assert_eq!(
        publish_confirmed(dir, sid, id, 2, None, |_, _, _, _| {
            PublishOutcome::Confirmed("fixture".into())
        })
        .unwrap(),
        PublishOutcome::Confirmed("fixture".into())
    );
}

#[test]
fn distinguish_community_targets() {
    let parent = |query: &str| identity(&format!("https://user.qzone.qq.com/123/mood/abc?{query}"));
    assert_eq!(
        parent("comment_id=1&comment_uin=234"),
        parent("comment_uin=234&comment_id=1")
    );
    assert_ne!(
        parent("comment_id=1&comment_uin=234"),
        parent("comment_id=2&comment_uin=234")
    );
    assert_eq!(
        identity("https://www.xiaoheihe.cn/app/bbs/link/123?share=1"),
        identity("https://xiaoheihe.cn/bbs/link/123/")
    );
    assert_ne!(
        identity("https://www.xiaoheihe.cn/app/bbs/link/123"),
        identity("https://www.xiaoheihe.cn/app/bbs/link/124")
    );
    assert_ne!(
        identity("https://user.qzone.qq.com/123/mood/abc"),
        identity("https://user.qzone.qq.com/124/mood/abc")
    );
    assert_eq!(
        identity("https://user.qzone.qq.com/123/mood/abc#reply"),
        identity("https://user.qzone.qq.com/123/mood/abc")
    );
    assert_ne!(
        identity("https://user.qzone.qq.com/share?id=123"),
        identity("https://user.qzone.qq.com/share?id=124")
    );
}

#[test]
fn cross_process_dispatch_guard() {
    let id = "1234567890abcdef1234567890abcdef";
    let key = "ORCA_TEST_COMMUNITY_LOCK_DIR";
    if let Some(path) = std::env::var_os(key) {
        let dir = Path::new(&path);
        assert!(
            dispatch_guard(dir, id)
                .unwrap_err()
                .to_string()
                .contains("平台尚未返回")
        );
        let _other = dispatch_guard(dir, "2234567890abcdef1234567890abcdef").unwrap();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let guard = dispatch_guard(root.path(), id).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("cross_process_dispatch_guard")
        .env(key, root.path())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    drop(guard);
    assert!(dispatch_guard(root.path(), id).is_ok());
}

#[test]
fn native_publication_is_reserved_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    crate::initialize(dir).unwrap();
    let call = |r: Value| crate::chat::command(dir, &r).unwrap();
    let agent = call(
        json!({"op":"put_session","kind":"agent","title":"测试","persona_id":"default","isolated":true}),
    );
    let sid = agent["id"].as_str().unwrap();
    let row = call(
        json!({"op":"create_community_draft","session_id":sid,"persona_id":"default",
        "persona_revision":1,"grant_revision":0,"draft":{"kind":"qzone_diary","target":"","source":"",
        "topic":"散步","angle":"雨后","body":"今天看到彩虹。"}}),
    );
    let id = row["id"].as_str().unwrap();
    let list = || call(json!({"op":"community_drafts","session_id":sid}));
    let publish = |v, result| {
        publish_confirmed(dir, sid, id, v, None, |kind, target, body, topic| {
            assert_eq!(
                (kind, target, body, topic),
                ("qzone_diary", "", "今天看到彩虹。", "散步")
            );
            assert_eq!(list()[0]["state"], "unknown");
            for action in ["sent", "unsent"] {
                let result = crate::chat::command(
                    dir,
                    &json!({"op":"change_community_draft",
                "session_id":sid,"id":id,"version":v+1,"action":action}),
                );
                assert!(result.unwrap_err().contains("平台尚未返回"));
            }
            assert_eq!(list()[0]["version"], v + 1);
            assert!(publish_confirmed(dir, sid, id, v, None, |_, _, _, _| panic!()).is_err());
            result
        })
        .unwrap()
    };
    assert_eq!(
        publish(1, PublishOutcome::Rejected),
        PublishOutcome::Rejected
    );
    assert_eq!(list()[0]["state"], "draft");
    assert_eq!(publish(3, PublishOutcome::Unknown), PublishOutcome::Unknown);
    crate::initialize(dir).unwrap();
    assert!(publish_confirmed(dir, sid, id, 4, None, |_, _, _, _| panic!()).is_err());
    call(
        json!({"op":"change_community_draft","session_id":sid,"id":id,"action":"unsent","version":4}),
    );
    publish(5, PublishOutcome::Confirmed("test-123".into()));
    assert_eq!(list()[0]["platform_receipt"], "test-123");
    assert_eq!(list()[0]["state"], "reported");
}

#[test]
fn manual_handoff_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    crate::initialize(root.path()).unwrap();
    let call = |r: Value| crate::chat::command(root.path(), &r);
    let agent = |title: &str| {
        call(json!({"op":"put_session","kind":"agent","title":title,"persona_id":"default","isolated":true})).unwrap()["id"].clone()
    };
    let sid = agent("评测");
    let other = agent("阅读");
    let mut d = json!({"kind":"bili_comment","target":"https://www.bilibili.com/video/BV1234567890","topic":"画质","angle":"对比帧率","body":"提升 30%","source":""});
    let create = |draft: &Value| {
        call(
            json!({"op":"create_community_draft","session_id":sid,"persona_id":"default","persona_revision":1,"grant_revision":0,"draft":draft}),
        )
    };
    let row = create(&d).unwrap();
    let mut shared = d.clone();
    shared["target"] = json!("https://m.bilibili.com/video/BV1234567890/?spm_id_from=333#reply");
    shared["angle"] = json!("其他角度");
    assert!(create(&shared).is_err());
    assert!(create(&d).is_err());
    let change = |v: i64, a: &str, d: &Value| {
        call(
            json!({"op":"change_community_draft","session_id":sid,"id":row["id"],"version":v,"action":a,"draft":d}),
        )
    };
    let mut redirected = d.clone();
    for target in [
        "https://www.bilibili.com/video/BV0987654321",
        "https://www.bilibili.com/video/BV1234567890?p=2",
    ] {
        redirected["target"] = json!(target);
        assert!(change(1, "edit", &redirected).is_err());
    }
    redirected["kind"] = json!("heybox_post");
    redirected["target"] = json!("");
    assert!(change(1, "edit", &redirected).is_err());
    assert!(change(1, "handoff", &d).is_err());
    d["source"] = json!("https://example.org/data");
    change(1, "edit", &d).unwrap();
    // Re-saving identical reviewed content must leave version 2 valid.
    change(2, "edit", &d).unwrap();
    assert!(change(1, "handoff", &d).is_err());
    let checked = |v: i64, reviewed: i64| {
        call(json!({"op":"change_community_draft",
        "session_id":sid,"id":row["id"],"version":v,"action":"handoff","numbers_reviewed_version":reviewed}))
    };
    assert!(change(2, "handoff", &d).is_err());
    assert!(checked(2, 1).is_err());
    assert_eq!(checked(2, 2).unwrap()["body"], d["body"]);
    crate::initialize(root.path()).unwrap();
    let list = |s: &Value| call(json!({"op":"community_drafts","session_id":s})).unwrap();
    assert_eq!(list(&other), json!([]));
    assert_eq!(list(&sid)[0]["state"], "unknown");
    for a in ["edit", "delete", "handoff"] {
        assert!(change(3, a, &d).is_err());
    }
    change(3, "unsent", &d).unwrap();
    assert!(checked(4, 2).is_err());
    checked(4, 4).unwrap();
    change(5, "sent", &d).unwrap();
    assert!(change(6, "handoff", &d).is_err());
    assert_eq!(list(&sid)[0]["state"], "reported");
    assert!(list(&sid)[0]["platform_receipt"].is_null());
}
