use super::*;

fn setup() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    crate::initialize(root.path()).unwrap();
    root
}
fn default_session(root: &Path) -> String {
    let v = command(root, &json!({"op":"snapshot"})).unwrap();
    v["sessions"][0]["id"].as_str().unwrap().to_owned()
}
fn other_session(root: &Path) -> String {
    command(
        root,
        &json!({"op":"put_session","title":"另一会话","persona_id":"default","isolated":false}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn turn(sid: &str, id: &str, user: &str) -> Value {
    json!({"op":"commit","session_id":sid,"persona_id":"default","turn_id":id,"user":user,"assistant":"答复","reasoning":"隐藏推理"})
}

#[test]
fn image_recall_prefers_matching_visible_turns_and_ignores_paths() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let save = |id: &str, caption: &str, answer: &str| {
        let mut req = turn(&sid, id, caption);
        req["has_image"] = json!(true);
        req["assistant"] = json!(answer);
        command(dir, &req).unwrap();
    };
    let read = |query: &str| {
        command(
            dir,
            &json!({"op":"context", "session_id":sid,
        "query":query, "recall_tokens":800}),
        )
        .unwrap()["identity"]["image_memory"]
            .clone()
    };
    save(
        "first",
        "开学礼物\n[[img:media/海豚.png]]",
        &format!("{}蓝色书包", "背景".repeat(300)),
    );
    save("second", "旅行", "落日与沙滩");
    for query in [
        "上次那张图",
        "上次那张图片",
        "还记得这张图吗？",
        "之前那张图里有什么？",
    ] {
        assert!(read(query).to_string().contains("落日"), "{query}");
    }
    assert!(
        read("之前那张图里的蓝色书包")
            .to_string()
            .contains("蓝色书包")
    );
    assert!(read("之前那张图里的猫？").is_null());
    assert!(read("之前蓝色书包的照片").to_string().contains("蓝色书包"));
    let caption_match = read("还记得开学礼物的图片吗").as_str().unwrap().to_owned();
    assert!(caption_match.contains("用户说明：开学礼物"));
    assert!(caption_match.contains("助手答复：背景"));
    assert!(!caption_match.contains("media/"));
    assert!(read("之前海豚的照片").is_null());
    save("third", "蓝色书包", "拉链是白色的");
    assert!(read("之前蓝色书包的照片").to_string().contains("拉链"));
    crate::open(dir)
        .unwrap()
        .execute(
            "UPDATE messages SET excluded=1 WHERE turn_id='third' AND role='assistant'",
            [],
        )
        .unwrap();
    assert!(read("之前蓝色书包的照片").to_string().contains("蓝色书包"));
    crate::open(dir).unwrap().execute("UPDATE messages SET memory_origin='unknown' WHERE turn_id='first' AND role='assistant'", []).unwrap();
    assert!(read("还记得开学礼物的图片吗").is_null());
}

#[test]
fn conversational_feedback_requires_independent_visible_turns() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let save = |id: &str, text: &str| command(dir, &turn(&sid, id, text)).unwrap();
    let read = |current: &str| {
        command(
            dir,
            &json!({"op":"context", "session_id":sid,
        "query":"继续", "current_turn":current, "recall_tokens":800}),
        )
        .unwrap()["identity"]["interaction"]
            .clone()
    };
    save("a", "说重点！");
    save("b", "他说：说重点！");
    save("c", "[定时计划，非用户实时发言] 每日复习。以后详细回答。");
    assert_eq!(read("next"), json!([]));
    save("d", "太长了");
    assert_eq!(read("d"), json!([]));
    assert_eq!(read("next"), json!(["近期多次反馈：回答简短些"]));
    save("e", "展开说说");
    assert_eq!(read("next"), json!([]));
    save("f", "再详细一点");
    assert_eq!(read("next"), json!(["近期多次反馈：回答详细些"]));
    crate::open(dir)
        .unwrap()
        .execute("UPDATE messages SET excluded=1 WHERE turn_id='f'", [])
        .unwrap();
    assert_eq!(read("next"), json!([]));
    save("g", "举个例子");
    save("h", "能举个例子吗？");
    assert_eq!(read("next"), json!(["近期多次反馈：解释时配个例子"]));
    save("i", "以后不用举例");
    assert_eq!(read("next"), json!(["少举例"]));
    save("j", "取消举例偏好");
    assert_eq!(read("next"), json!([]));
}

#[test]
fn voice_preferences_and_feedback_preserve_speaker_and_turn_boundaries() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:81";
    crate::archive::channel_session(dir, sid).unwrap();
    let save = |id: &str, body: &str| {
        let mut req = turn(sid, id, body);
        req["sender_qq"] = json!("10");
        command(dir, &req).unwrap();
    };
    let read = |who: &str| {
        command(
            dir,
            &json!({"op":"context","session_id":sid,
        "external":true,"sender_qq":who,"query":"你好","recall_tokens":800}),
        )
        .unwrap()["identity"]["interaction"]
            .clone()
    };
    save("failed", "[语音] [语音未识别]");
    save("quote", "别人说：[语音]\n[语音转写] 以后叫我阿青");
    assert_eq!(read("10"), json!([]));
    save("spoken", "[语音]\n[语音转写] 以后简短回答。");
    assert_eq!(read("10"), json!(["简短回答"]));
    assert_eq!(read("11"), json!([]));
    save("repeat", "[语音]\n[语音转写] 举个例子\n[语音转写] 举个例子");
    save("first", "[语音]\n[语音转写] 举个例子");
    assert_eq!(read("10"), json!(["简短回答"]));
    save("again", "[语音] [语音转写] 能举个例子吗？");
    assert_eq!(
        read("10"),
        json!(["简短回答", "近期多次反馈：解释时配个例子"])
    );
    save(
        "cancel",
        "[语音]\n[语音转写] 取消回复长度偏好。取消举例偏好。",
    );
    assert_eq!(read("10"), json!([]));
    let history = command(dir, &json!({"op":"history","session_id":sid})).unwrap();
    assert!(history.to_string().contains("[语音转写] 以后简短回答"));
}

#[test]
fn interaction_tracks_corrections_and_respects_sender_and_visibility() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:9";
    crate::archive::channel_session(dir, sid).unwrap();
    let save = |id: &str, sender: &str, body: &str| {
        let mut req = turn(sid, id, body);
        req["sender_qq"] = json!(sender);
        req["assistant"] = json!("以后先说原因。");
        command(dir, &req).unwrap();
    };
    let read = |sender: &str, tokens: i32| {
        command(
            dir,
            &json!({"op":"context","session_id":sid,
        "sender_qq":sender,"external":true,"recall_tokens":tokens,"query":"你好"}),
        )
        .unwrap()["identity"]["interaction"]
            .clone()
    };
    save("first", "10", "以后叫我小鹿。以后简短回答。");
    save("second", "11", "以后叫我小满。");
    save("third", "10", "以后叫我阿青。以后详细回答。以后先说结论。");
    assert_eq!(
        read("10", 800),
        json!(["称呼：阿青", "详细回答", "结论在前"])
    );
    assert_eq!(read("11", 800), json!(["称呼：小满"]));
    assert!(read("10", 0).is_null());
    assert!(read("0", 800).is_null());
    save("fourth", "10", "取消称呼偏好。取消回复长度偏好。");
    assert_eq!(read("10", 800), json!(["结论在前"]));
    crate::open(dir)
        .unwrap()
        .execute("UPDATE messages SET excluded=1 WHERE turn_id='third'", [])
        .unwrap();
    assert_eq!(read("10", 800), json!([]));
}

#[test]
fn first_group_question_uses_default_interests_without_reviving_trashed_chats() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:77";
    let db = crate::open(dir).unwrap();
    db.execute(
        "UPDATE personas SET prompt='兴趣：天文摄影、围棋' WHERE id='default'",
        [],
    )
    .unwrap();
    assert!(group_topic(dir, sid, 10, "围棋怎么布局？"));
    assert!(!group_topic(dir, sid, 10, "海水鱼缸需要过滤吗？"));
    assert!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
            [sid],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    crate::archive::channel_session(dir, sid).unwrap();
    db.execute(
        "UPDATE sessions SET deleted_at=CURRENT_TIMESTAMP WHERE id=?",
        [sid],
    )
    .unwrap();
    assert!(!group_topic(dir, sid, 10, "围棋怎么布局？"));
}

#[test]
fn group_topics_use_only_declared_interests_and_visible_local_exchanges() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:51";
    crate::archive::channel_session(dir, sid).unwrap();
    let db = crate::open(dir).unwrap();
    db.execute(
        "UPDATE personas SET prompt='普通人设句子。\n兴趣：天文摄影、围棋' WHERE id='default'",
        [],
    )
    .unwrap();
    assert!(group_topic(dir, sid, 10, "围棋怎么布局？"));
    assert!(!group_topic(dir, sid, 10, "普通人设句子？"));
    let mut req = turn(sid, "past", "上次那个海水鱼缸怎么换水？");
    req["sender_qq"] = json!("10");
    command(dir, &req).unwrap();
    let question = "海水鱼缸需要过滤吗？";
    assert!(group_topic(dir, sid, 10, question));
    assert!(!group_topic(dir, sid, 11, question));
    assert!(!group_topic(dir, sid, 0, question));
    db.execute("UPDATE messages SET excluded=1 WHERE role='assistant'", [])
        .unwrap();
    assert!(!group_topic(dir, sid, 10, question));
}

#[test]
fn relationship_titles_require_separate_visible_days() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:82";
    crate::archive::channel_session(dir, sid).unwrap();
    for (id, body) in [
        ("one", "看了《三体》和《围城》"),
        ("two", "《三体》《三体》讨论"),
    ] {
        let mut req = turn(sid, id, body);
        req["sender_qq"] = json!("10");
        command(dir, &req).unwrap();
    }
    let read = |who: &str| {
        command(
            dir,
            &json!({"op":"context","session_id":sid,
        "external":true,"sender_qq":who,"query":"三体","recall_tokens":800}),
        )
        .unwrap()["identity"]["relationship"]["recurring_titles"]
            .clone()
    };
    assert!(read("10").is_null());
    let db = crate::open(dir).unwrap();
    db.execute_batch(
        "INSERT INTO daily_memory(session_id,persona,person,day,body,compressed)
        SELECT session_id,persona,person,date(day,'-1 day'),body,compressed FROM daily_memory;
        UPDATE memory_sources SET day=date(day,'-1 day') WHERE message_id IN
        (SELECT id FROM messages WHERE turn_id='one');",
    )
    .unwrap();
    assert_eq!(read("10"), json!(["三体"]));
    assert!(read("11").is_null());
    db.execute(
        "UPDATE messages SET excluded=1 WHERE turn_id='one' AND role='assistant'",
        [],
    )
    .unwrap();
    assert!(read("10").is_null());
}

#[test]
fn relationship_counts_only_visible_completed_exchanges() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:21";
    crate::archive::channel_session(dir, sid).unwrap();
    let read = |current: &str| {
        command(
            dir,
            &json!({"op":"context","session_id":sid,
        "query":"你好","sender_qq":"10","external":true,"current_turn":current,
        "recall_tokens":800}),
        )
        .unwrap()["identity"]["relationship"]
            .clone()
    };
    for (id, sender, body) in [
        ("one", "10", "你好"),
        ("two", "10", "又见面了"),
        ("other", "11", "你好"),
        ("plan", "10", "[定时计划，非用户实时发言] 定时读取"),
    ] {
        let mut req = turn(sid, id, body);
        req["sender_qq"] = json!(sender);
        command(dir, &req).unwrap();
    }
    assert_eq!(read("next")["turns"], 2);
    assert_eq!(read("next")["days"], 1);
    assert_eq!(read("two")["turns"], 1);
    let db = crate::open(dir).unwrap();
    db.execute(
        "UPDATE messages SET excluded=1 WHERE role='assistant' AND turn_id='two'",
        [],
    )
    .unwrap();
    assert_eq!(read("next")["turns"], 1);
    let (id, _, _) = delivery::receive(
        dir,
        delivery::Incoming {
            source: sid,
            sender: 10,
            external_id: 99,
            digest: &[99; 32],
            text: "待回执",
            managed: true,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(read("next")["turns"], 1);
    assert!(delivery::sending(dir, id, false).unwrap());
    delivery::finish(dir, id, "sent", "确认", Some("收到"), None).unwrap();
    assert_eq!(read("next")["turns"], 2);
}

#[test]
fn mixed_group_delivery_stays_visible_but_does_not_enter_personal_memory() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:42";
    let (id, _, archived) = delivery::receive_segment(
        dir,
        delivery::Incoming {
            source: sid,
            sender: 0,
            external_id: 2,
            digest: &[2; 32],
            text: "[群成员10] 我喜欢围棋\n[群成员11] 我喜欢游泳",
            managed: true,
        },
        &[[1; 32]],
    )
    .unwrap()
    .unwrap();
    assert!(archived);
    assert!(delivery::sending(dir, id, false).unwrap());
    delivery::finish(dir, id, "sent", "确认", Some("收到"), None).unwrap();
    assert_eq!(
        command(dir, &json!({"op":"history","session_id":sid}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for sender in ["0", "10", "11"] {
        let ctx = command(
            dir,
            &json!({"op":"context","session_id":sid,
            "external":true,"sender_qq":sender,"recall_tokens":800,"query":"还记得围棋吗？"}),
        )
        .unwrap();
        assert_eq!(ctx["history"], json!([]));
        assert_eq!(ctx["recall"], json!([]));
        assert_eq!(ctx["identity"]["daily"], json!([]));
    }
}

#[test]
fn segment_keys_and_receipt_commit_together() {
    let root = setup();
    let dir = root.path();
    let db = crate::open(dir).unwrap();
    let reserve = || {
        delivery::receive_segment(
            dir,
            delivery::Incoming {
                source: "onebot:1:group:42",
                sender: 10,
                external_id: 3,
                digest: &[3; 32],
                text: "整段",
                managed: true,
            },
            &[[1; 32], [2; 32]],
        )
    };
    db.execute_batch(
        "CREATE TRIGGER interrupt_segment BEFORE INSERT ON segment_seen
        WHEN EXISTS(SELECT 1 FROM segment_seen) BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    assert!(reserve().is_err());
    for key in 1..=3 {
        assert!(!delivery::already_received(dir, &[key; 32]).unwrap());
    }
    db.execute_batch("DROP TRIGGER interrupt_segment").unwrap();
    assert!(reserve().unwrap().is_some());
    drop(db);
    for key in 1..=3 {
        assert!(delivery::already_received(dir, &[key; 32]).unwrap());
    }
    assert!(reserve().unwrap().is_none());
    assert_eq!(delivery::recover(dir).unwrap().len(), 1);
}

#[test]
fn late_ack_is_atomic_and_transient_turns_never_archive_content() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:55";
    command(
        dir,
        &json!({"op":"save_people","enabled":true,"owner":{},"share_owner":false,
        "revision":0,"qq_allowlist":["10"],"qq_transient":true}),
    )
    .unwrap();
    let receive = |n: u8, sender, text: &str| {
        delivery::receive(
            dir,
            delivery::Incoming {
                source: sid,
                sender,
                external_id: n.into(),
                digest: &[n; 32],
                text,
                managed: true,
            },
        )
        .unwrap()
    };
    let (id, _, cache) = receive(1, 10, "第一条").unwrap();
    assert!(cache);
    assert!(receive(1, 10, "第一条").is_none());
    assert!(delivery::sending(dir, id, false).unwrap());
    delivery::finish(dir, id, "delivery_failure", "拒绝", Some("第一答"), None).unwrap();
    let (second, _, _) = receive(2, 10, "第二条").unwrap();
    assert!(delivery::sending(dir, second, false).unwrap());
    let (third, _, cache) = receive(3, 30, "禁止保存").unwrap();
    assert!(!cache);
    assert!(delivery::sending(dir, third, false).unwrap());
    assert!(
        !delivery::finish(
            dir,
            third,
            "delivery_failure",
            "拒绝",
            Some("禁止保存回复"),
            None
        )
        .unwrap()
    );
    assert!(!delivery::sending(dir, third, false).unwrap());
    let receipts = delivery::recover(dir).unwrap();
    assert!(receipts[0].candidate.is_none());
    assert_eq!(receipts[1].status, "uncertain");
    assert!(!delivery::sending(dir, second, false).unwrap());
    assert_eq!(receipts[2].candidate.as_deref(), Some("第一答"));
    assert!(delivery::sending(dir, id, false).unwrap());
    let db = crate::open(dir).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_ack BEFORE UPDATE ON delivery_receipts WHEN new.status='sent'
        BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    let ack = || delivery::finish(dir, id, "sent", "确认", Some("第一答"), None);
    assert!(ack().is_err());
    let history = || command(dir, &json!({"op":"history","session_id":sid})).unwrap();
    assert_eq!(history().as_array().unwrap().len(), 2);
    db.execute_batch("DROP TRIGGER fail_ack").unwrap();
    ack().unwrap();
    ack().unwrap();
    let result = history();
    assert_eq!(result.as_array().unwrap().len(), 3);
    assert_eq!(result[1]["text"], "第一答");
    assert_eq!(result[1]["turn_id"], result[0]["turn_id"]);
    assert_eq!(result[2]["text"], "第二条");
    assert_eq!(
        command(
            dir,
            &json!({"op":"search","session_id":sid,"query":"禁止保存"})
        )
        .unwrap(),
        json!([])
    );
    crate::backup::command(dir, &json!({"op":"backup_export"})).unwrap();
    let backup = std::fs::read_to_string(dir.join("backup-export.json")).unwrap();
    assert!(!backup.contains("禁止保存") && !backup.contains("delivery_receipts"));
}

#[test]
fn explicit_recall_checks_person_and_sources_after_sixty_one_days() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:1:group:9";
    crate::archive::channel_session(dir, sid).unwrap();
    for (sender, body) in [
        ("10", "我喜欢紫罗兰。约定暗号是青瓷瓶。"),
        ("11", "青瓷瓶另外一个人的私密记录。"),
    ] {
        let mut req = turn(sid, sender, body);
        req["sender_qq"] = json!(sender);
        req["assistant"] = json!("建议你喜欢茉莉花。");
        command(dir, &req).unwrap();
    }
    let db = crate::open(dir).unwrap();
    db.execute_batch(
        "UPDATE messages SET ts=datetime('now','-61 days');
        UPDATE daily_memory SET day=date('now','localtime','-61 days');",
    )
    .unwrap();
    let list = command(dir, &json!({"op":"daily_memories","session_id":sid})).unwrap();
    let own = list
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["person"] == "10")
        .unwrap();
    assert_eq!(own["seqs"], json!([1]));
    assert!(!own["body"].as_str().unwrap().contains("茉莉花"));
    db.execute_batch("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<60)
        INSERT INTO daily_memory(session_id,persona,person,day,body,compressed)
        SELECT 'onebot:1:group:9','default','10',date('now','localtime','-'||x||' days'),'日常',1 FROM n;").unwrap();
    let mut req =
        json!({"op":"context","session_id":sid,"sender_qq":"10","external":true,"query":"青瓷瓶"});
    assert_eq!(command(dir, &req).unwrap()["recall"], json!([]));
    req["query"] = json!("之前的青瓷瓶暗号是什么");
    let ctx = command(dir, &req).unwrap();
    assert_eq!(ctx["identity"]["daily"].as_array().unwrap().len(), 60);
    assert!(ctx["recall"].to_string().contains("约定暗号"));
    assert!(!ctx.to_string().contains("私密记录"));
    req["current_turn"] = json!("10");
    assert_eq!(command(dir, &req).unwrap()["recall"], json!([]));
    command(
        dir,
        &json!({"op":"save_people","enabled":true,"owner":{},"share_owner":false,
        "revision":0,"qq_allowlist":[],"qq_paused":true}),
    )
    .unwrap();
    req["current_turn"] = Value::Null;
    let ctx = command(dir, &req).unwrap();
    assert_eq!(ctx["recall"], json!([]));
    assert_eq!(ctx["identity"]["daily"], json!([]));
}

#[test]
fn snapshot_bootstraps_once_and_trash_restores() {
    let root = setup();
    let dir = root.path();
    let session = default_session(dir);
    let snap = command(dir, &json!({"op":"snapshot"})).unwrap();
    assert_eq!(snap["personas"].as_array().unwrap().len(), 1);
    assert_eq!(snap["sessions"][0]["id"], session);
    command(dir, &turn(&session, "first", "你好")).unwrap();
    let history = json!({"op":"history","session_id":session});
    command(dir, &json!({"op":"trash","session_id":session})).unwrap();
    assert!(command(dir, &history).is_err());
    let snap = command(dir, &json!({"op":"snapshot"})).unwrap();
    assert_eq!(snap["trash"][0]["id"], session);
    assert_ne!(snap["sessions"][0]["id"], session);
    command(dir, &json!({"op":"restore","session_id":session})).unwrap();
    assert_eq!(command(dir, &history).unwrap()[0]["text"], "你好");
}

#[test]
fn commit_is_atomic_idempotent_and_paged() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let req = turn(&sid, "once", "你好");
    let first = command(dir, &req).unwrap();
    assert_eq!(first["duplicate"], false);
    assert_eq!(first["seq"], 2);
    let second = command(dir, &req).unwrap();
    assert_eq!(second["duplicate"], true);
    let mut conflict = req.clone();
    conflict["assistant"] = json!("不同内容");
    assert!(command(dir, &conflict).is_err());
    let db = crate::open(dir).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reply BEFORE INSERT ON messages WHEN new.role='assistant' BEGIN SELECT RAISE(ABORT,'private'); END;").unwrap();
    assert!(
        !command(dir, &turn(&sid, "another", "新输入"))
            .unwrap_err()
            .contains("private")
    );
    assert_eq!(
        command(dir, &json!({"op":"history","session_id":sid}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let older = command(
        dir,
        &json!({"op":"history","session_id":sid,"before":2,"limit":1}),
    )
    .unwrap();
    assert_eq!(older[0]["seq"], 1);
    assert_eq!(older[0]["role"], "user");
}

#[test]
fn persona_isolation_hides_history_and_search_but_keeps_facts() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    command(
        dir,
        &json!({"op":"put_fact","session_id":sid,"text":"共享偏好","shared":true}),
    )
    .unwrap();
    let p = command(
        dir,
        &json!({"op":"put_persona","name":"另一人格","prompt":"新提示"}),
    )
    .unwrap();
    command(dir, &turn(&sid, "a", "旧人格的消息")).unwrap();
    let mut change =
        json!({"op":"put_session","id":sid,"title":"对话","persona_id":p["id"],"isolated":true});
    command(dir, &change).unwrap();
    assert!(command(dir, &turn(&sid, "b", "错人格")).is_err());
    let ctx = json!({"op":"context","session_id":sid,"query":"旧人格"});
    let result = command(dir, &ctx).unwrap();
    assert_eq!(result["history"], json!([]));
    assert_eq!(result["recall"], json!([]));
    assert_eq!(result["facts"], json!([]));
    let mut fact_query = ctx.clone();
    fact_query["query"] = json!("共享偏好");
    assert_eq!(
        command(dir, &fact_query).unwrap()["facts"],
        json!(["共享偏好"])
    );
    change["isolated"] = json!(false);
    command(dir, &change).unwrap();
    let result = command(dir, &ctx).unwrap();
    assert_eq!(result["history"][0]["seq"], 1);
    assert!(!result.to_string().contains("隐藏推理"));
}

#[test]
fn facts_enforce_unicode_budget_revisions_and_write_once_per_turn() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let context = command(dir, &json!({"op":"context","session_id":sid,"query":""})).unwrap();
    let mut create = json!({"op":"put_fact","session_id":sid,"text":"𠮷".repeat(101),"shared":false,"turn_id":"test",
        "persona_id":context["persona_id"],"persona_revision":context["persona_revision"],
        "fact_versions":context["fact_versions"],"grant_revision":0});
    assert!(command(dir, &create).is_err());
    create["text"] = json!("𠮷".repeat(100));
    let id = command(dir, &create).unwrap()["id"].clone();
    assert!(
        command(
            dir,
            &json!({"op":"put_fact","session_id":sid,"text":"x","shared":false})
        )
        .is_err()
    );
    let mut edit =
        json!({"op":"put_fact","session_id":sid,"id":id,"revision":1,"text":"新","shared":false});
    command(dir, &edit).unwrap();
    assert!(command(dir, &edit).is_err());
    create["text"] = json!("x");
    assert!(command(dir, &create).is_err());
    let other = other_session(dir);
    assert_eq!(
        command(dir, &json!({"op":"facts","session_id":other})).unwrap(),
        json!([])
    );
    assert!(
        command(
            dir,
            &json!({"op":"delete_fact","session_id":other,"id":id,"revision":2})
        )
        .is_err()
    );
    for revision in 2..=23 {
        edit["revision"] = json!(revision);
        edit["text"] = json!(revision.to_string());
        command(dir, &edit).unwrap();
    }
    let versions = command(dir, &json!({"op":"fact_history","session_id":sid,"id":id})).unwrap();
    assert_eq!(versions.as_array().unwrap().len(), 20);
    assert_eq!(versions[0]["revision"], 23);
}

#[test]
fn chinese_and_english_search_respects_session_and_recall_budget() {
    let root = setup();
    let dir = root.path();
    let one = default_session(dir);
    let two = other_session(dir);
    command(dir, &turn(&one, "1", "今天大明湖风景很好 Blue whales")).unwrap();
    command(dir, &turn(&two, "1", "大明湖 私人内容 whales")).unwrap();
    for query in ["大明湖", "湖", "WHALES"] {
        let result = command(dir, &json!({"op":"search","session_id":one,"query":query})).unwrap();
        assert_eq!(result.as_array().unwrap().len(), 1);
        assert_eq!(result[0]["seq"], 1);
        assert_eq!(result[0]["session_id"], one);
    }
    for index in 2..=9 {
        command(dir, &turn(&one, &index.to_string(), "蓝色 whales")).unwrap();
    }
    let mut ctx = json!({"op":"context","session_id":one,"query":"whales"});
    assert_eq!(
        command(dir, &ctx).unwrap()["recall"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    ctx["total_tokens"] = json!(3);
    assert_eq!(command(dir, &ctx).unwrap()["recall"], json!([]));
}

#[test]
fn disabled_connections_hide_bindings_and_deleting_cascades() {
    let root = setup();
    let dir = root.path();
    let db = crate::open(dir).unwrap();
    db.execute("INSERT INTO providers(id,name,protocol,base_url,enabled) VALUES('test','本地','openai-compatible','https://example.invalid',1)",[]).unwrap();
    let add = json!({"op":"put_model","provider_id":"test","name":"demo"});
    let saved = command(dir, &add).unwrap();
    assert_eq!(command(dir, &add).unwrap(), saved);
    let bind = json!({"op":"bind","model_id":saved["id"],"purpose":"chat"});
    command(dir, &bind).unwrap();
    let snapshot = json!({"op":"snapshot"});
    assert_eq!(
        command(dir, &snapshot).unwrap()["bindings"]["chat"],
        saved["id"]
    );
    db.execute("UPDATE providers SET enabled=0", []).unwrap();
    assert!(command(dir, &bind).is_err());
    assert_eq!(command(dir, &snapshot).unwrap()["bindings"], json!({}));
    db.execute("DELETE FROM providers", []).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM models)+(SELECT count(*) FROM model_bindings)",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn daily_memory_rolls_over_once_and_rebuilds_by_sender() {
    let root = setup();
    let dir = root.path();
    let sid = "onebot:100:group:200";
    crate::archive::channel_session(dir, sid).unwrap();
    let db = crate::open(dir).unwrap();
    let cfg = json!({"op":"save_people","enabled":true,"owner":{"qq":"123","address":"测试地址","birthday":"1992-02-29"},
        "share_owner":true,"revision":0,"qq_allowlist":["123","456"]});
    command(dir, &cfg).unwrap();
    for (id, body) in [
        ("123", "记住我喜欢在星期五去公园散步。周六去看书。"),
        ("456", "乙喜欢游泳。"),
        ("789", "不要记下这条话。"),
    ] {
        let mut t = turn(sid, id, body);
        t["sender_qq"] = json!(id);
        command(dir, &t).unwrap();
    }
    let list = json!({"op":"daily_memories","session_id":sid});
    let today = command(dir, &list).unwrap();
    assert_eq!(today.as_array().unwrap().len(), 2);
    let ctx =
        json!({"op":"context","session_id":sid,"external":true,"sender_qq":"123","query":"喜欢"});
    let before = command(dir, &ctx).unwrap();
    assert_eq!(before["identity"]["owner"], true);
    assert!(!before.to_string().contains("测试地址"));
    assert_eq!(before["history"].as_array().unwrap().len(), 2);
    db.execute_batch("UPDATE messages SET ts=datetime('now','-3 days'); UPDATE daily_memory SET day=date('now','localtime','-3 days')").unwrap();
    let past = command(dir, &list).unwrap();
    assert_eq!(command(dir, &list).unwrap(), past);
    for i in 0..2 {
        assert_eq!(past[i]["compressed"], true);
        assert!(
            past[i]["body"].as_str().unwrap().chars().count()
                <= today[i]["body"].as_str().unwrap().chars().count() * 3 / 10
        );
    }
    let after = command(dir, &ctx).unwrap();
    assert_eq!(after["history"], json!([]));
    assert_eq!(after["identity"]["daily"].as_array().unwrap().len(), 1);
    assert_eq!(
        command(dir, &json!({"op":"history","session_id":sid}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        6
    );
    let mut changed = cfg;
    changed["revision"] = json!(1);
    changed["qq_allowlist"] = json!(["456"]);
    command(dir, &changed).unwrap();
    let filtered = command(dir, &list).unwrap();
    assert_eq!(filtered.as_array().unwrap().len(), 1);
    assert_eq!(filtered[0]["person"], "456");
    assert_eq!(command(dir, &ctx).unwrap()["identity"]["daily"], json!([]));
}

#[test]
fn ordered_routes_are_atomic_and_large_context_reads_more_than_100_messages() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let db = crate::open(dir).unwrap();
    db.execute_batch("INSERT INTO providers(id,name,protocol,base_url,enabled) VALUES('p','模拟','openai-compatible','https://example.invalid',1);
        INSERT INTO models VALUES('a','p','a'),('b','p','b');").unwrap();
    command(
        dir,
        &json!({"op":"bind","purpose":"chat","model_ids":["b","a"]}),
    )
    .unwrap();
    assert!(
        command(
            dir,
            &json!({"op":"bind","purpose":"chat","model_ids":["a","a"]})
        )
        .is_err()
    );
    let snap = command(dir, &json!({"op":"snapshot"})).unwrap();
    assert_eq!(snap["routes"]["chat"], json!(["b", "a"]));
    assert_eq!(snap["bindings"]["chat"], "b");
    crate::archive::settings(dir, &json!({"op":"save_settings","context_tokens":2097152})).unwrap();
    command(dir,&json!({"op":"model_profile","model_id":"a","profile":{"context_tokens":1000000},"expected_revision":0})).unwrap();
    assert!(
        crate::archive::settings(dir, &json!({"op":"save_settings","context_tokens":2097153}))
            .is_err()
    );
    db.execute("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<120)
        INSERT INTO messages(id,session_id,seq,type,role,text,persona_id,turn_id)
        SELECT x,?,x,'message',CASE x%2 WHEN 1 THEN 'user' ELSE 'assistant' END,hex(zeroblob(5000)),'default',(x-1)/2 FROM n",[&sid]).unwrap();
    let ctx=command(dir,&json!({"op":"context","session_id":sid,"total_tokens":1000000,"limit":1000,"query":"","recall_tokens":0})).unwrap();
    assert_eq!(ctx["history"].as_array().unwrap().len(), 120);
}

#[test]
fn v5_upgrade_retains_selection_and_backfills_only_identifiable_people() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut db = crate::open(dir).unwrap();
    crate::migrate(&mut db, &crate::MIGRATIONS[..5]).unwrap();
    db.execute_batch("INSERT INTO providers(id,name,protocol,base_url,enabled) VALUES('p','模拟','openai-compatible','https://example.invalid',1);
        INSERT INTO models VALUES('a','p','a');
        INSERT INTO model_bindings VALUES('chat','a');
        INSERT INTO sessions(id,title,current_persona_id) VALUES('onebot:1:private:2','私聊','default'),('onebot:1:group:2','群聊','default');
        INSERT INTO messages(id,session_id,seq,ts,type,role,text,persona_id)
        SELECT id,id,1,datetime('now','-2 days'),'message','user','喜欢旅行和远足','default' FROM sessions;").unwrap();
    crate::initialize(dir).unwrap();
    assert_eq!(
        command(dir, &json!({"op":"snapshot"})).unwrap()["routes"]["chat"],
        json!(["a"])
    );
    command(dir, &json!({"op":"memory_tick"})).unwrap();
    let memories = command(
        dir,
        &json!({"op":"daily_memories","session_id":"onebot:1:private:2"}),
    )
    .unwrap();
    assert_eq!(memories[0]["person"], "2");
    assert_eq!(memories[0]["compressed"], true);
    assert_eq!(
        command(
            dir,
            &json!({"op":"daily_memories","session_id":"onebot:1:group:2"})
        )
        .unwrap(),
        json!([])
    );
}
#[test]
fn fact_recall_is_direct_plus_one_sparse_shared_term_hop() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    let add = |text: &str, shared: bool| {
        command(
            dir,
            &json!({"op":"put_fact","session_id":sid,"text":text,"shared":shared}),
        )
        .unwrap();
    };
    add("我喜欢爵士乐，周末去蓝鲸书店。", false);
    add("蓝鲸书店的常客推荐了桂花茶。", false);
    add("桂花茶要用温水冲泡。", false);
    add("晚安。", false);
    let recall = |query: &str| {
        command(
            dir,
            &json!({"op":"context","session_id":sid,"query":query,
        "recall_tokens":800,"explicit":true}),
        )
        .unwrap()["facts"]
            .clone()
    };
    let result = recall("爵士乐");
    assert_eq!(result.as_array().unwrap().len(), 2);
    assert!(result.to_string().contains("蓝鲸书店的常客"));
    assert!(!result.to_string().contains("桂花茶要用温水"));
    assert_eq!(recall("棒球"), json!([]));
}

#[test]
fn daily_memory_excludes_explicit_work_turns_but_keeps_original_history() {
    let root = setup();
    let dir = root.path();
    let sid = default_session(dir);
    for (id, body) in [
        ("casual", "周末想去公园散步。"),
        ("work", "帮我调试代码，修复这个报错。"),
        ("report", "帮我写一份周报。"),
        ("ordinary", "我喜欢喝乌龙茶。"),
    ] {
        command(dir, &turn(&sid, id, body)).unwrap();
    }
    let list = command(dir, &json!({"op":"daily_memories","session_id":sid})).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(
        list[0]["body"]
            .as_str()
            .unwrap()
            .contains("周末想去公园散步")
    );
    let body = list[0]["body"].as_str().unwrap();
    assert!(!body.contains("调试代码"));
    assert!(!body.contains("周报"));
    let history = command(dir, &json!({"op":"history","session_id":sid})).unwrap();
    assert!(history.to_string().contains("帮我调试代码"));
    assert!(history.to_string().contains("帮我写一份周报"));
}

#[test]
fn owner_private_chat_recalls_both_ways_without_merging_history() {
    let root = setup();
    let dir = root.path();
    let app = default_session(dir);
    let private = "onebot:1:private:123";
    let group = "onebot:1:group:123";
    let stranger = "onebot:1:private:456";
    let second = "onebot:2:private:123";
    for sid in [group, stranger, second] {
        crate::archive::channel_session(dir, sid).unwrap();
    }
    let mut cfg = json!({"op":"save_people","revision":0,"enabled":true,"owner":{"qq":"123","address":"私人资料"},"share_owner":true,"qq_allowlist":[],"owner_chat_memory":true});
    cfg["revision"] = command(dir, &cfg).unwrap()["revision"].clone();
    command(dir, &turn(&app, "a", "以后叫我小鹿。海岛旅行带草帽。")).unwrap();
    command(dir, &turn(&app, "b", "帮我写代码处理海岛订单")).unwrap();
    command(
        dir,
        &turn(&app, "c", "[定时计划，非用户实时发言] 海岛定时通知"),
    )
    .unwrap();
    let (id, turn_id, _) = delivery::receive(
        dir,
        delivery::Incoming {
            source: private,
            sender: 123,
            external_id: 1,
            digest: &[3; 32],
            text: "以后叫我小满。海岛旅行带相机。",
            managed: true,
        },
    )
    .unwrap()
    .unwrap();
    let mut request = json!({"op":"context","session_id":private,"external":true,"sender_qq":"123","query":"海岛旅行","current_turn":turn_id});
    let inbound = command(dir, &request).unwrap();
    assert_eq!(inbound["identity"]["interaction"], json!(["称呼：小鹿"]));
    assert!(
        inbound["identity"]["owner_memories"]
            .to_string()
            .contains("草帽")
    );
    assert_eq!(inbound["history"], json!([]));
    for hidden in ["订单", "定时通知", "私人资料", "相机", "隐藏推理"] {
        assert!(!inbound.to_string().contains(hidden));
    }
    assert!(delivery::sending(dir, id, false).unwrap());
    delivery::finish(dir, id, "sent", "确认", Some("海岛助手回复"), None).unwrap();
    let app_request = json!({"op":"context","session_id":app,"query":"海岛旅行"});
    let local = command(dir, &app_request).unwrap();
    assert_eq!(local["identity"]["interaction"], json!(["称呼：小满"]));
    assert!(
        local["identity"]["owner_memories"]
            .to_string()
            .contains("相机")
    );
    assert!(!local["history"].to_string().contains("相机"));
    assert!(!local.to_string().contains("海岛助手回复"));
    request["current_turn"] = json!("next");
    request["session_id"] = json!(second);
    let across = command(dir, &request).unwrap()["identity"].to_string();
    assert!(across.contains("相机") && across.contains("草帽"));
    for (sid, sender) in [
        (group, "123"),
        (stranger, "456"),
        (stranger, "123"),
        (private, "456"),
    ] {
        request["session_id"] = json!(sid);
        request["sender_qq"] = json!(sender);
        let result = command(dir, &request).unwrap();
        assert!(result["identity"]["owner_memories"].is_null());
        assert!(!result.to_string().contains("草帽"));
    }
    for (key, value) in [
        ("owner_chat_memory", json!(false)),
        ("owner_chat_memory", json!(true)),
        ("owner", json!({"qq":"456"})),
        ("owner", json!({"qq":"123"})),
        ("qq_paused", json!(true)),
    ] {
        cfg[key] = value;
        cfg["revision"] = command(dir, &cfg).unwrap()["revision"].clone();
        let ctx = command(dir, &app_request).unwrap();
        let linked = cfg["owner_chat_memory"] == true
            && cfg["owner"]["qq"] == "123"
            && cfg["qq_paused"] != true;
        assert_eq!(ctx["identity"].to_string().contains("相机"), linked);
    }
}

#[test]
fn owner_memory_rechecks_visibility_policy_and_persona() {
    let root = setup();
    let dir = root.path();
    let app = default_session(dir);
    let sid = "onebot:1:private:123";
    let group = "onebot:1:group:123";
    let db = crate::open(dir).unwrap();
    let mut cfg = json!({"op":"save_people","revision":0,"enabled":true,"owner":{"qq":"123"},"share_owner":false,"qq_allowlist":[]});
    db.execute(
        "INSERT OR REPLACE INTO app_settings(key,value) VALUES('people_memory',?)",
        [cfg.to_string()],
    )
    .unwrap();
    assert_eq!(
        command(dir, &json!({"op":"get_people"})).unwrap()["owner_chat_memory"],
        false
    );
    cfg["owner_chat_memory"] = json!(true);
    command(dir, &cfg).unwrap();
    for (source, id, body) in [
        (sid, "qq", "海岛私聊"),
        (group, "group", "海岛群聊"),
        (sid, "hidden", "海岛隐藏"),
        (sid, "old", "海岛旧版"),
    ] {
        crate::archive::channel_session(dir, source).unwrap();
        let mut msg = turn(source, id, body);
        msg["sender_qq"] = json!("123");
        command(dir, &msg).unwrap();
    }
    db.execute_batch("UPDATE messages SET excluded=1 WHERE turn_id='hidden'; UPDATE messages SET persona_revision='999' WHERE turn_id='old';").unwrap();
    let query = json!({"op":"context","session_id":app,"query":"海岛"});
    let get = |req: &Value| command(dir, req).unwrap()["identity"]["owner_memories"].clone();
    let found = get(&query);
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert!(found.to_string().contains("海岛私聊"));
    for (key, value) in [
        ("scheduled", json!(true)),
        ("recall_tokens", json!(0)),
        ("external", json!(true)),
    ] {
        let mut limited = query.clone();
        limited[key] = value;
        assert!(get(&limited).is_null());
    }
    command(dir, &json!({"op":"trash","session_id":sid})).unwrap();
    assert_eq!(get(&query), json!([]));
    command(dir, &json!({"op":"restore","session_id":sid})).unwrap();
    assert_eq!(get(&query), found);
    cfg["revision"] = json!(1);
    cfg["qq_allowlist"] = json!(["456"]);
    command(dir, &cfg).unwrap();
    assert!(get(&query).is_null());
}
