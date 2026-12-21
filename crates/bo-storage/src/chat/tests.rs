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
    assert_eq!(result["facts"][0], "共享偏好");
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
