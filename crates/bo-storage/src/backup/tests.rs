use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use tempfile::tempdir;

fn title(dir: &Path) -> String {
    crate::open(dir)
        .unwrap()
        .query_row("SELECT title FROM sessions", [], |r| r.get(0))
        .unwrap()
}
fn write(root: &Path, name: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn restored_image_description_remains_available_for_recall() {
    use crate::chat::command;
    let from = tempdir().unwrap();
    let to = tempdir().unwrap();
    for dir in [from.path(), to.path()] {
        crate::initialize(dir).unwrap();
    }
    let snapshot = command(from.path(), &json!({"op":"snapshot"})).unwrap();
    let session = &snapshot["sessions"][0]["id"];
    command(from.path(), &json!({"op":"commit","session_id":session,"persona_id":"default",
        "turn_id":"photo","user":"这张好看吗","assistant":"可以当头像","reasoning":"","has_image":true,
        "image_description":"蓝色书包放在木桌旁"})).unwrap();
    run(from.path(), "backup_export", None, &[]).unwrap();
    fs::copy(from.path().join(EXPORT), to.path().join(IMPORT)).unwrap();
    run(to.path(), "backup_restore", None, &[]).unwrap();
    let context = command(
        to.path(),
        &json!({"op":"context","session_id":session,
        "query":"还记得蓝色书包的照片吗","recall_tokens":800}),
    )
    .unwrap();
    assert!(
        context["identity"]["image_memory"]
            .as_str()
            .unwrap()
            .contains("当时的识图描述：蓝色书包放在木桌旁")
    );
}

#[test]
fn restore_v8_does_not_reintroduce_the_managed_relay() {
    use sha2::{Digest, Sha256};

    let root = tempdir().unwrap();
    let dir = root.path();
    crate::initialize(dir).unwrap();
    let db = crate::open(dir).unwrap();
    let policy = crate::chat::memory::portable(&db).unwrap();
    let records = [
        json!(["blue-orca-home", 1, 8, 1]),
        json!([
            "providers",
            "dafeiyu_account",
            "relay",
            "openai-compatible",
            "https://api.dafeiyu.bond/v1",
            60,
            1,
            "t",
            "t"
        ]),
        json!(["models", "m", "dafeiyu_account", "mock"]),
        json!(["model_bindings", "chat", "m", 0]),
        json!(["personas", "default", "default", "", 1]),
        json!(["sessions", "s", "history", "t", "t", "default", null, 0]),
        json!(["memory_policy", policy]),
    ];
    let body: String = records.iter().map(|row| format!("{row},\n")).collect();
    let digest = format!("{:x}", Sha256::digest(body.as_bytes()));
    write(
        dir,
        IMPORT,
        format!("[\n{body}{}\n]\n", json!(["end", digest])),
    );
    let counts = run(dir, "backup_restore", None, &[]).unwrap();
    for name in ["providers", "models", "model_bindings"] {
        assert_eq!(counts[name], 0);
    }
    assert!(crate::providers::list(dir).unwrap().is_empty());
    assert_eq!(title(dir), "history");
}

#[test]
fn restore_intersects_rules_and_roundtrips_only_portable_model_settings() {
    use crate::chat::command;
    let from = tempdir().unwrap();
    let to = tempdir().unwrap();
    for (dir, ids, owner) in [
        (from.path(), json!(["11", "12"]), "不应导出的住址"),
        (to.path(), json!(["12", "13"]), "本机资料"),
    ] {
        crate::initialize(dir).unwrap();
        command(
            dir,
            &json!({"op":"save_people","owner":{"address":owner},"share_owner":true,
            "revision":0,"enabled":true,"qq_allowlist":ids,"qq_transient":dir==from.path()}),
        )
        .unwrap();
    }
    crate::open(from.path())
        .unwrap()
        .execute_batch(
            "INSERT INTO providers(id,name,protocol,base_url,enabled)
        VALUES('p','模拟','openai-compatible','https://example.invalid',1);
        INSERT INTO models VALUES('m','p','模拟');",
        )
        .unwrap();
    command(
        from.path(),
        &json!({"op":"model_profile","model_id":"m","expected_revision":0,
        "profile":{"context_tokens":1000000,"thinking":true}}),
    )
    .unwrap();
    command(
        from.path(),
        &json!({"op":"model_compatibility","model_id":"m","expected_revision":0,
        "reasoning_compatibility":{"response_field":"thought"}}),
    )
    .unwrap();
    run(from.path(), "backup_export", None, &[]).unwrap();
    let bytes = fs::read_to_string(from.path().join(EXPORT)).unwrap();
    assert!(!bytes.contains("不应导出") && !bytes.contains("share_owner"));
    write(to.path(), IMPORT, &bytes);
    run(to.path(), "backup_restore", None, &[]).unwrap();
    let people = || command(to.path(), &json!({"op":"get_people"})).unwrap();
    assert_eq!(people()["qq_allowlist"], json!(["12"]));
    assert_eq!(people()["owner"]["address"], "本机资料");
    assert_eq!(people()["qq_transient"], true);
    let db = crate::open(to.path()).unwrap();
    assert!(db.query_row("SELECT json_extract(value,'$.profile.context_tokens')=1000000 FROM app_settings WHERE key='model_profile:m'",[],|r|r.get::<_,bool>(0)).unwrap());
    assert!(db.query_row("SELECT json_extract(value,'$.config.response_field')='thought' FROM app_settings WHERE key='model_compatibility:m'",[],|r|r.get::<_,bool>(0)).unwrap());
    run(to.path(), "backup_rollback", None, &[]).unwrap();
    assert_eq!(people()["qq_allowlist"], json!(["12", "13"]));
    assert_eq!(people()["qq_transient"], false);
    let mut local = people();
    local["op"] = json!("save_people");
    local["qq_allowlist"] = json!(["99"]);
    command(to.path(), &local).unwrap();
    run(to.path(), "backup_restore", None, &[]).unwrap();
    assert_eq!(people()["qq_paused"], true);
    assert_eq!(people()["qq_allowlist"], json!(["99"]));
}

#[test]
fn old_backup_without_policy_pauses_qq() {
    use sha2::{Digest, Sha256};
    let root = tempdir().unwrap();
    let dir = root.path();
    crate::initialize(dir).unwrap();
    for version in [5, 6] {
        let records = format!(
            "[\"blue-orca-home\",1,{version},0],\n[\"personas\",\"default\",\"模拟\",\"角色\",1],\n"
        );
        let hash = format!("{:x}", Sha256::digest(records.as_bytes()));
        write(
            dir,
            IMPORT,
            format!("[\n{records}[\"end\",\"{hash}\"]\n]\n"),
        );
        run(dir, "backup_restore", None, &[]).unwrap();
        assert_eq!(
            crate::chat::command(dir, &json!({"op":"get_people"})).unwrap()["qq_paused"],
            true
        );
    }
}

#[test]
fn legacy_uuid_distinguishes_qq_web_and_unknown_senders() {
    let root = tempdir().unwrap();
    let dir = root.path();
    crate::initialize(dir).unwrap();
    crate::chat::command(
        dir,
        &json!({"op":"save_people","owner":{},"enabled":true,"share_owner":false,
        "revision":0,"qq_allowlist":["11"]}),
    )
    .unwrap();
    let old = dir.join(LEGACY);
    write(&old,"memory/sessions/mixed/episodes/day.jsonl",[
        json!({"type":"message","role":"user","origin":{"channel":"qq"},"sender":"11","text":"蓝鲸甲"}),
        json!({"type":"message","role":"user","channel":"onebot","sender":12,"text":"蓝鲸乙"}),
        json!({"type":"message","role":"user","text":"蓝鲸未知"}),
        json!({"type":"message","role":"user","channel":"web","text":"主人原话"}),
    ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n"));
    run(dir, "backup_legacy", None, &[]).unwrap();
    let list =
        crate::chat::command(dir, &json!({"op":"daily_memories","session_id":"mixed"})).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(list.to_string().contains("蓝鲸甲") && list.to_string().contains("主人原话"));
    let ctx = crate::chat::command(
        dir,
        &json!({"op":"context","session_id":"mixed","query":"以前的蓝鲸"}),
    )
    .unwrap();
    assert!(!ctx.to_string().contains("蓝鲸"));
}

#[test]
fn wal_snapshot_omits_keys_and_restores_previous_local_data() {
    let from = tempdir().unwrap();
    let to = tempdir().unwrap();
    crate::initialize(from.path()).unwrap();
    crate::initialize(to.path()).unwrap();
    let db = crate::open(from.path()).unwrap();
    db.execute_batch("INSERT INTO providers(id,name,protocol,base_url,enabled,api_key_cipher) VALUES('p','合成','openai-compatible','https://example.invalid',1,CAST('synthetic-secret' AS BLOB));
        INSERT INTO sessions(id,title,current_persona_id) VALUES('s','已提交','default');
        INSERT INTO facts(id,session_id,text) VALUES('a','s','初始');
        UPDATE facts SET text='新内容',revision=2 WHERE id='a';
        INSERT INTO runtime_options(id,config) VALUES(1,'{\"permission\":\"full\"}');
        BEGIN IMMEDIATE; UPDATE sessions SET title='未提交';").unwrap();
    let counts = run(from.path(), "backup_export", None, &[]).unwrap();
    assert_eq!(counts["fact_history"], 1);
    db.execute_batch("COMMIT").unwrap();
    let bytes = fs::read_to_string(from.path().join(EXPORT)).unwrap();
    assert!(!bytes.contains("synthetic-secret") && !bytes.contains("permission"));
    assert!(serde_json::from_str::<Value>(&bytes).unwrap().is_array());
    write(to.path(), IMPORT, &bytes);
    let db = crate::open(to.path()).unwrap();
    db.execute_batch(
        "INSERT INTO sessions(id,title,current_persona_id) VALUES('old','保留','default');
        INSERT INTO runtime_options(id,config) VALUES(1,'{}')",
    )
    .unwrap();
    assert_eq!(run(to.path(), "backup_restore", None, &[]).unwrap(), counts);
    assert_eq!(title(to.path()), "已提交");
    assert!(db.query_row("SELECT api_key_cipher IS NULL AND enabled=0 AND NOT EXISTS(SELECT 1 FROM runtime_options) FROM providers",[],|r|r.get::<_,bool>(0)).unwrap());
    run(to.path(), "backup_rollback", None, &[]).unwrap();
    assert_eq!(title(to.path()), "保留");
}

#[test]
fn malformed_interrupted_and_out_of_root_packages_leave_live_data_unchanged() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    crate::initialize(dir).unwrap();
    let db = crate::open(dir).unwrap();
    db.execute_batch(
        "INSERT INTO sessions(id,title,current_persona_id) VALUES('s','导出','default')",
    )
    .unwrap();
    let voice = "media/tts/voice/a.ogg";
    let other = "media/tts/voice/b.ogg";
    let bytes = [b"OggS".as_slice(), &[0; 70000]].concat();
    write(dir, voice, &bytes);
    run(dir, "backup_export", None, &[]).unwrap();
    let data = fs::read_to_string(dir.join(EXPORT)).unwrap();
    db.execute_batch("UPDATE sessions SET title='当前'")
        .unwrap();
    write(dir, BEFORE, "prior");
    for bad in [
        data[..data.len() - 5].to_owned(),
        data.replace(voice, "../out.ogg"),
        data.replace(voice, other),
        data.replace("导出", "变更"),
    ] {
        write(dir, IMPORT, bad);
        assert!(run(dir, "backup_restore", None, &[]).is_err());
        assert_eq!(title(dir), "当前");
        assert!(!dir.join(other).exists());
        assert_eq!(fs::read_to_string(dir.join(BEFORE)).unwrap(), "prior");
    }
    db.execute_batch("CREATE TRIGGER simulate_interrupt BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT,'stop'); END;").unwrap();
    write(dir, IMPORT, data);
    assert!(run(dir, "backup_restore", None, &[]).is_err());
    assert_eq!(title(dir), "当前");
    assert_eq!(fs::read(dir.join(voice)).unwrap(), bytes);
}

#[test]
fn legacy_read_only_import_roundtrips_sources_missing_and_unsafe_media() {
    let root = tempdir().unwrap();
    let dir = root.path();
    crate::initialize(dir).unwrap();
    let old = dir.join(LEGACY);
    let cfg=json!({"providers":[{"id":"p","base_url":"https://example.invalid/v1","api_key":"synthetic-secret"}],
        "models":[{"id":"m","provider":"p","model":"mock"}],"model_bindings":{"chat":"m"},
        "personas":{"a":{"name":"甲","file":"memory/personas/a.md","permission":"full"}}}).to_string();
    write(&old, "config/config.json", &cfg);
    write(&old, "memory/personas/a.md", "合成提示");
    write(&old, "memory/facts.md", "共享");
    write(
        &old,
        "memory/index.json",
        r#"{"sessions":[{"id":"s","title":"合成","persona":"a"}]}"#,
    );
    let episode=json!({"id":"evt","type":"message","role":"user","session":"s","text":"资料 [[img:memory/uploads/s/a.png]] [[voice:plugins/tts/data/voice/say-a.wav]] [[img:memory/uploads/s/no.png]] [[img:memory/uploads/../bad.png]]"}).to_string();
    write(&old, "memory/sessions/s/episodes/2026-12.jsonl", &episode);
    write(&old,"memory/sessions/s/knowledge/state.json",json!({"local_facts":{"text":"独立"},"diaries":[{"id":"d","text":"日记","source_ids":["evt"]}]}).to_string());
    let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    let wav=b"RIFF&\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
    write(&old, "memory/uploads/s/a.png", &png);
    write(&old, "plugins/tts/data/voice/say-a.wav", wav);
    write(&old, "plugins/untrusted/index.js", "not-data");
    let report = run(dir, "backup_legacy", None, &[]).unwrap();
    for name in [
        "models",
        "providers",
        "personas",
        "sessions",
        "messages",
        "diaries",
        "missing_count",
        "rejected",
    ] {
        assert_eq!(report[name], 1);
    }
    assert_eq!(report["facts"], 2);
    assert_eq!(report["media"], 2);
    assert_eq!(
        fs::read_to_string(old.join("config/config.json")).unwrap(),
        cfg
    );
    assert_eq!(
        fs::read_to_string(old.join("memory/sessions/s/episodes/2026-12.jsonl")).unwrap(),
        episode
    );
    let report = run(dir, "backup_export", None, &[]).unwrap();
    assert_eq!(report["diary_sources"], 1);
    let target = tempdir().unwrap();
    crate::initialize(target.path()).unwrap();
    let data = fs::read_to_string(dir.join(EXPORT)).unwrap();
    assert!(
        !data.contains("synthetic-secret") && !data.contains("not-data") && !data.contains("../")
    );
    write(target.path(), IMPORT, data);
    assert_eq!(
        run(target.path(), "backup_restore", None, &[]).unwrap(),
        report
    );
    assert_eq!(
        fs::read(target.path().join("media/uploads/s/a.png")).unwrap(),
        png
    );
    assert_eq!(
        fs::read(target.path().join("media/tts/voice/say-a.wav")).unwrap(),
        wav
    );
    let db = crate::open(target.path()).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT message_id FROM diary_sources WHERE diary_id='d'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "evt"
    );
}

#[cfg(unix)]
#[test]
fn symlink_is_not_followed() {
    let tmp = tempdir().unwrap();
    let outside = tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), tmp.path().join("media")).unwrap();
    assert!(
        checked(
            &tmp.path().canonicalize().unwrap(),
            "media/uploads/s/a.png",
            true
        )
        .is_err()
    );
    assert!(!outside.path().join("uploads").exists());
}
