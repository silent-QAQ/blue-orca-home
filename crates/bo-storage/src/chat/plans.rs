use super::*;
use jiff::{
    Timestamp,
    civil::{DateTime, Time},
    tz::{AmbiguousOffset, TimeZone},
};

fn next_daily(now: i64, time: &str, zone: &str) -> ChatResult<i64> {
    let invalid = || Input("每日计划需要有效的 HH:mm 和 IANA 时区");
    let bytes = time.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 2 || b.is_ascii_digit())
        || zone.len() > 100
    {
        return Err(invalid());
    }
    let clock: Time = time.parse().map_err(|_| invalid())?;
    let zone = TimeZone::get(zone).map_err(|_| invalid())?;
    let now = Timestamp::from_second(now).map_err(|_| invalid())?;
    let mut date = zone.to_datetime(now).date();
    for _ in 0..4 {
        let candidate = zone.to_ambiguous_timestamp(DateTime::from_parts(date, clock));
        // A skipped wall time has no execution; a repeated time only uses its first occurrence.
        if !matches!(candidate.offset(), AmbiguousOffset::Gap { .. }) {
            let stamp = candidate.earlier().map_err(|_| invalid())?;
            if stamp > now {
                return Ok(stamp.as_second());
            }
        }
        date = date.tomorrow().map_err(|_| invalid())?;
    }
    Err(invalid())
}

fn advance(
    now: i64,
    due: i64,
    period: i64,
    time: Option<&str>,
    zone: Option<&str>,
) -> ChatResult<i64> {
    if due > now {
        return Ok(due);
    }
    match (time, zone) {
        (Some(time), Some(zone)) => next_daily(now, time, zone),
        (None, None) if period > 0 => Ok(due + period * (1 + (now - due) / period)),
        _ => Err(INVALID),
    }
}

const RUNNABLE: &str = "FROM agent_plans a JOIN sessions s ON s.id=a.sid
    JOIN personas p ON p.id=a.persona AND p.revision=a.revision
    WHERE s.deleted_at IS NULL AND s.current_persona_id=a.persona AND a.enabled=1";

fn require_active(db: &Connection, s: &Session<'_>, turn: &str) -> ChatResult<()> {
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_plans
         WHERE sid=? AND persona=? AND revision=? AND run=? AND enabled AND lease>unixepoch())",
        params![s.id, s.persona, s.revision, turn],
        |r| r.get(0),
    )?;
    if active {
        Ok(())
    } else {
        Err(Input("计划已失效"))
    }
}

pub(super) fn command(db: &Connection, req: &Value, op: &str) -> ChatResult<Value> {
    if op == "has_plans" {
        let wait: Option<i64> = db.query_row(
            &format!("SELECT min(max(a.due,a.lease)) - unixepoch() {RUNNABLE}"),
            [],
            |r| r.get(0),
        )?;
        return Ok(json!({"has":wait.is_some(),"wait_seconds":wait.map(|n| n.max(0))}));
    }
    if op == "claim_plan" {
        // Advance before dispatch. A crash skips this occurrence; never replay a backlog.
        let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        let row=db.query_row(&format!("SELECT a.id,a.sid,a.task,a.persona,a.revision,a.due,a.period,a.daily_time,a.daily_zone
            {RUNNABLE} AND a.due<=?1 AND a.lease<=?1 ORDER BY a.due LIMIT 1"),[now],|r|Ok((string(r,0)?,string(r,1)?,string(r,2)?,string(r,3)?,r.get::<_,i64>(4)?,r.get(5)?,r.get(6)?,r.get::<_,Option<String>>(7)?,r.get::<_,Option<String>>(8)?))).optional()?;
        let Some((id, sid, task, persona, revision, due, period, time, zone)) = row else {
            return Ok(Value::Null);
        };
        let next = advance(now, due, period, time.as_deref(), zone.as_deref())?;
        let run = new_id(db)?;
        db.execute(
            "UPDATE agent_plans SET run=?,lease=?,status='执行中',due=? WHERE id=?",
            params![run, now + 600, next, id],
        )?;
        return Ok(
            json!({"session_id":sid,"turn_id":run,"plan_id":id,"persona":persona,"revision":revision,"text":format!("[定时计划，非用户实时发言] {task}")}),
        );
    }
    if op == "finish_plan" {
        db.execute(
            "UPDATE agent_plans SET run=NULL,lease=0,status=? WHERE run=?",
            params![text(req, "status", 512)?, token(req, "turn_id")?],
        )?;
        return Ok(Value::Null);
    }
    let s = Session::load(db, token(req, "session_id")?)?;
    if !s.id.starts_with("agent:") {
        return Err(INVALID);
    }
    match op {
        "plan_active" => {
            require_active(db, &s, token(req, "turn_id")?)?;
        }
        "add_plan" => {
            let task = text(req, "task", 8000)?;
            let minutes = number(req, "minutes", 1440, 5, 525600)?;
            let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
            let (time, zone) = if req["daily"].is_null() {
                (None, None)
            } else {
                if ["minutes", "delay", "first_at"]
                    .iter()
                    .any(|&k| !req[k].is_null())
                {
                    return Err(Input("每日计划不能同时设置固定间隔或首次执行时间"));
                }
                (
                    Some(req["daily"]["time"].as_str().ok_or(INVALID)?),
                    Some(req["daily"]["zone"].as_str().ok_or(INVALID)?),
                )
            };
            let due = if let (Some(time), Some(zone)) = (time, zone) {
                next_daily(now, time, zone)?
            } else if req["first_at"].is_null() {
                now + number(req, "delay", minutes, 0, 525600)? * 60
            } else {
                if !req["delay"].is_null() {
                    return Err(Input("首次执行只能指定等待分钟或日期时间中的一种"));
                }
                req["first_at"]
                    .as_i64()
                    .filter(|t| (now + 1..=now + 525600 * 60).contains(t))
                    .ok_or(Input("首次执行时间须在未来 365 天内"))?
            };
            if db.execute("INSERT INTO agent_plans(id,sid,persona,revision,task,period,due,daily_time,daily_zone) SELECT ?,?,?,?,?,?,?,?,? WHERE (SELECT count(*) FROM agent_plans)<128",params![new_id(db)?,s.id,s.persona,s.revision,task,minutes*60,due,time,zone])?==0{return Err(Input("计划已满，请删除旧计划"))}
        }
        "change_plan" => {
            let id = token(req, "id")?;
            let run: Option<String> = db
                .query_row(
                    "SELECT run FROM agent_plans WHERE id=? AND sid=? AND persona=?",
                    params![id, s.id, s.persona],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(INVALID)?;
            match req["action"].as_str() {
                Some("delete") => {
                    db.execute("DELETE FROM agent_plans WHERE id=?", [id])?;
                }
                Some("pause") => {
                    db.execute("UPDATE agent_plans SET enabled=0,run=NULL,lease=0,status='已暂停' WHERE id=?",[id])?;
                }
                Some("resume") => {
                    let (now, due, period, time, zone) = db.query_row(
                        "SELECT unixepoch(),due,period,daily_time,daily_zone FROM agent_plans WHERE id=? AND revision=? AND enabled=0",
                        params![id,s.revision], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,
                            r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?)))
                        .optional()?.ok_or(Input("人格或状态已变化，请重新创建"))?;
                    let next = advance(now, due, period, time.as_deref(), zone.as_deref())?;
                    db.execute(
                        "UPDATE agent_plans SET enabled=1,due=?,status='待执行',lease=0 WHERE id=?",
                        params![next, id],
                    )?;
                }
                _ => return Err(INVALID),
            }
            return Ok(json!({"stop":run}));
        }
        "plans" => {
            let mut stmt=db.prepare("SELECT id,task,period/60,due,enabled,CASE WHEN revision<>?3 THEN '人格版本已变化，请重建计划' WHEN run IS NOT NULL AND lease<=unixepoch() THEN '已中断' ELSE status END,daily_time,daily_zone FROM agent_plans WHERE sid=?1 AND persona=?2 ORDER BY due")?;
            let rows=stmt.query_map(params![s.id,s.persona,s.revision],|r|{
                let daily = match r.get::<_,Option<String>>(6)? {
                    Some(time) => json!({"time":time,"zone":string(r,7)?}),
                    None => Value::Null,
                };
                Ok(json!({"id":string(r,0)?,"task":string(r,1)?,"minutes":r.get::<_,i64>(2)?,"due":r.get::<_,i64>(3)?,"enabled":r.get::<_,bool>(4)?,"status":string(r,5)?,"daily":daily}))
            })?.collect::<Result<Vec<_>,_>>()?;
            return Ok(json!(rows));
        }
        "study_sharing" => {
            if let Some(value) = req.get("enabled") {
                let enabled = value.as_bool().ok_or(INVALID)?;
                db.execute(
                    "UPDATE sessions SET study_share_revision=? WHERE id=?",
                    params![enabled.then_some(s.revision), s.id],
                )?;
            }
            let enabled: bool = db.query_row(
                "SELECT COALESCE(study_share_revision=?,0) FROM sessions WHERE id=?",
                params![s.revision, s.id],
                |r| r.get(0),
            )?;
            return Ok(json!({"enabled":enabled}));
        }
        "clear_notes" => {
            db.execute(
                "DELETE FROM study_notes WHERE sid=? AND persona=?",
                params![s.id, s.persona],
            )?;
        }
        "save_note" => {
            check_tool_access(db, &s, req)?;
            let turn = token(req, "turn_id")?;
            if req["scheduled"] == true {
                require_active(db, &s, turn)?;
            }
            let sources = label(req, "sources", 2000)?;
            let body = text(req, "body", 12000)?;
            db.execute(
                "INSERT INTO study_notes(sid,persona,turn,sources,body)
                SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM study_notes
                WHERE sid=?1 AND persona=?2 AND turn=?3 AND sources=?4 AND body=?5)",
                params![s.id, s.persona, turn, sources, body],
            )?;
        }
        _ => return Err(INVALID),
    }
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn study_sharing_is_opt_in_relevant_and_revocable() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req).unwrap();
        let session = |kind: &str| {
            call(json!({"op":"put_session","kind":kind,
            "title":"学习","persona_id":"default","isolated":true}))["id"]
                .clone()
        };
        let (origin, other, chat) = (session("agent"), session("agent"), session("chat"));
        call(
            json!({"op":"save_note","session_id":origin,"turn_id":"learn",
            "grant_revision":0,"persona_id":"default","persona_revision":1,
            "sources":"https://example.org/a","body":"青瓷烧制"}),
        );
        let context = |sid: &Value, query: &str| {
            call(json!({
                "op":"context","session_id":sid,"query":query
            }))["study_notes"]
                .clone()
        };
        let set =
            |enabled| call(json!({"op":"study_sharing","session_id":origin,"enabled":enabled}));
        assert_eq!(context(&other, "青瓷"), json!([]));
        assert_eq!(set(true)["enabled"], true);
        assert!(
            context(&other, "青瓷")[0]
                .as_str()
                .unwrap()
                .contains("https://example.org/a")
        );
        let recalled = call(
            json!({"op":"recall_memory","session_id":other,"query":"青瓷",
            "grant_revision":0,"persona_id":"default","persona_revision":1}),
        );
        assert_eq!(recalled["study_notes"].as_array().unwrap().len(), 1);
        assert_eq!(context(&other, "葡萄"), json!([]));
        assert_eq!(context(&chat, "青瓷"), json!([]));
        let different =
            call(json!({"op":"put_persona","name":"另一人格","prompt":"整理资料"}))["id"].clone();
        let separate = call(json!({"op":"put_session","kind":"agent",
            "title":"独立任务","persona_id":different,"isolated":true}))["id"]
            .clone();
        assert_eq!(context(&separate, "青瓷"), json!([]));
        assert_eq!(set(false)["enabled"], false);
        assert_eq!(context(&other, "青瓷"), json!([]));
        set(true);
        call(json!({"op":"trash","session_id":origin}));
        assert_eq!(context(&other, "青瓷"), json!([]));
        call(json!({"op":"restore","session_id":origin}));
        assert_eq!(context(&other, "青瓷"), json!([]));
        assert_eq!(context(&origin, "青瓷").as_array().unwrap().len(), 1);
        set(true);
        call(json!({"op":"put_persona","id":"default","name":"更新的人格","prompt":"整理资料"}));
        assert_eq!(context(&other, "青瓷"), json!([]));
    }

    #[test]
    fn daily_schedule_skips_gaps_and_uses_first_fold_only() {
        let stamp = |s: &str| s.parse::<Timestamp>().unwrap().as_second();
        let zone = "America/New_York";
        for (now, time, next) in [
            ("2027-03-13T14:00:00Z", "09:00", "2027-03-14T13:00:00Z"),
            ("2027-03-14T05:00:00Z", "02:30", "2027-03-15T06:30:00Z"),
            ("2027-11-07T04:00:00Z", "01:30", "2027-11-07T05:30:00Z"),
            ("2027-11-07T05:30:00Z", "01:30", "2027-11-08T06:30:00Z"),
        ] {
            assert_eq!(next_daily(stamp(now), time, zone).unwrap(), stamp(next));
        }
        assert!(next_daily(0, "24:00", zone).is_err());
        assert!(next_daily(0, "09:00", "Invalid/Zone").is_err());
    }

    #[test]
    fn daily_plan_claim_and_resume_keep_the_saved_zone() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req).unwrap();
        let sid = call(json!({"op":"put_session","kind":"agent","title":"每日学习",
            "persona_id":"default","isolated":true}))["id"]
            .clone();
        let daily = json!({"time":"09:00","zone":"Asia/Shanghai"});
        call(json!({"op":"add_plan","session_id":sid,"task":"学习","daily":daily}));
        let list = || call(json!({"op":"plans","session_id":sid}));
        let row = &list()[0];
        let id = &row["id"];
        let first = row["due"].as_i64().unwrap();
        assert_eq!(row["daily"], daily);
        let db = crate::open(root.path()).unwrap();
        let expire = || {
            db.execute("UPDATE agent_plans SET due=unixepoch()-172800", [])
                .unwrap()
        };
        expire();
        assert_eq!(call(json!({"op":"claim_plan"}))["plan_id"], *id);
        assert_eq!(list()[0]["due"], first);
        call(json!({"op":"change_plan","session_id":sid,"id":id,"action":"pause"}));
        expire();
        call(json!({"op":"change_plan","session_id":sid,"id":id,"action":"resume"}));
        assert_eq!(list()[0]["due"], first);
        assert!(call(json!({"op":"claim_plan"})).is_null());
    }

    #[test]
    fn scheduled_note_write_requires_the_current_plan_lease() {
        for action in ["pause", "delete"] {
            let root = tempdir().unwrap();
            crate::initialize(root.path()).unwrap();
            let call = |req: Value| crate::chat::command(root.path(), &req);
            let sid = call(json!({"op":"put_session","kind":"agent","title":"学习",
                "persona_id":"default","isolated":true}))
            .unwrap()["id"]
                .clone();
            call(json!({"op":"add_plan","session_id":sid,"task":"学习","minutes":5,"delay":0}))
                .unwrap();
            let claim = call(json!({"op":"claim_plan"})).unwrap();
            let mut note = json!({"op":"save_note","session_id":sid,"turn_id":claim["turn_id"],
                "grant_revision":0,"persona_id":"default","persona_revision":1,
                "scheduled":true,"sources":"https://example.org/a","body":"已核对资料"});
            call(note.clone()).unwrap();
            call(
                json!({"op":"change_plan","session_id":sid,"id":claim["plan_id"],"action":action}),
            )
            .unwrap();
            note["body"] = json!("停止后才提交的资料");
            assert_eq!(call(note).unwrap_err(), "计划已失效");
            let db = crate::open(root.path()).unwrap();
            let bodies = db
                .prepare("SELECT body FROM study_notes")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(bodies, ["已核对资料"]);
        }
    }

    #[test]
    fn notes_retain_same_turn_sources_and_recall_older_matches() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req);
        let sid = call(json!({"op":"put_session","kind":"agent","title":"学习",
            "persona_id":"default","isolated":true}))
        .unwrap()["id"]
            .clone();
        let mut req = json!({"op":"save_note","session_id":sid,"turn_id":"learn",
            "grant_revision":0,"persona_id":"default","persona_revision":1,
            "sources":"https://example.org/a","body":"青瓷烧制"});
        call(req.clone()).unwrap();
        call(req.clone()).unwrap();
        req["sources"] = json!("https://example.org/b");
        req["body"] = json!("青瓷釉色");
        call(req.clone()).unwrap();
        for i in 0..6 {
            req["body"] = json!(format!("地理资料{i}"));
            call(req.clone()).unwrap();
        }
        req["persona_revision"] = json!(2);
        assert!(call(req.clone()).is_err());
        req["persona_revision"] = json!(1);
        req["op"] = json!("recall_memory");
        req["query"] = json!("青瓷");
        let found = call(req.clone()).unwrap();
        let notes = found["study_notes"].as_array().unwrap();
        assert_eq!(notes.len(), 2);
        assert!(notes[0].as_str().unwrap().contains("example.org/b"));
        assert!(notes[1].as_str().unwrap().contains("青瓷烧制"));
        req["op"] = json!("context");
        assert_eq!(call(req.clone()).unwrap()["study_notes"][0], notes[0]);
        req["recall_tokens"] = json!(0);
        assert_eq!(call(req).unwrap()["study_notes"], json!([]));
    }

    #[test]
    fn plan_availability_follows_session_and_persona_validity() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req).unwrap();
        let sid = call(json!({"op":"put_session","kind":"agent","title":"学习",
            "persona_id":"default","isolated":true}))["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let has = || call(json!({"op":"has_plans"}))["has"] == true;
        assert!(!has());
        call(json!({"op":"add_plan","session_id":sid,"task":"学习","minutes":5,"delay":0}));
        assert!(has());
        let db = crate::open(root.path()).unwrap();
        db.execute(
            "UPDATE sessions SET deleted_at=CURRENT_TIMESTAMP WHERE id=?",
            [&sid],
        )
        .unwrap();
        assert!(!has());
        assert!(call(json!({"op":"claim_plan"})).is_null());
        db.execute("UPDATE sessions SET deleted_at=NULL WHERE id=?", [&sid])
            .unwrap();
        assert!(!has());
        let plan = call(json!({"op":"plans","session_id":sid}))[0]["id"].clone();
        call(json!({"op":"change_plan","session_id":sid,"id":plan,"action":"resume"}));
        assert!(has());
        db.execute(
            "UPDATE personas SET revision=revision+1 WHERE id='default'",
            [],
        )
        .unwrap();
        assert!(!has());
        assert!(call(json!({"op":"claim_plan"})).is_null());
        assert_eq!(
            call(json!({"op":"plans","session_id":sid}))[0]["status"],
            "人格版本已变化，请重建计划"
        );
    }

    #[test]
    fn absolute_first_run_is_persisted_and_rejects_invalid_inputs() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req);
        let sid = call(json!({"op":"put_session","kind":"agent","title":"学习",
            "persona_id":"default","isolated":true}))
        .unwrap()["id"]
            .clone();
        let db = crate::open(root.path()).unwrap();
        let now: i64 = db
            .query_row("SELECT unixepoch()", [], |r| r.get(0))
            .unwrap();
        let first = now + 6123;
        let mut req = json!({"op":"add_plan","session_id":sid,"task":"学习",
            "minutes":60,"first_at":first});
        req["delay"] = json!(0);
        assert!(call(req.clone()).is_err());
        req.as_object_mut().unwrap().remove("delay");
        for value in [
            json!(now - 1),
            json!(now + 366 * 86400),
            json!(first.to_string()),
            json!(1.5),
        ] {
            req["first_at"] = value;
            assert!(call(req.clone()).is_err());
        }
        req["first_at"] = json!(first);
        call(req).unwrap();
        let list = call(json!({"op":"plans","session_id":sid})).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["due"], first);
        assert_eq!(list[0]["minutes"], 60);
        assert!(call(json!({"op":"claim_plan"})).unwrap().is_null());
    }

    #[test]
    fn resume_preserves_first_delay_and_skips_missed_occurrences() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let call = |req: Value| crate::chat::command(root.path(), &req).unwrap();
        let agent = call(
            json!({"op":"put_session","kind":"agent","title":"定时学习","persona_id":"default","isolated":true}),
        );
        let sid = &agent["id"];
        call(json!({"op":"add_plan","session_id":sid,"task":"学习","minutes":60,"delay":15}));
        let db = crate::open(root.path()).unwrap();
        let (id, first, wait): (String, i64, i64) = db
            .query_row("SELECT id,due,due-unixepoch() FROM agent_plans", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert!((890..=900).contains(&wait));
        let change = |action: &str| {
            call(json!({"op":"change_plan","session_id":sid,"id":id,"action":action}))
        };
        for missed in [0, 3] {
            change("pause");
            db.execute(
                "UPDATE agent_plans SET due=? WHERE id=?",
                params![first - missed * 3600i64, id],
            )
            .unwrap();
            change("resume");
            let due: i64 = db
                .query_row("SELECT due FROM agent_plans WHERE id=?", [&id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(due, first);
            assert!(call(json!({"op":"claim_plan"})).is_null());
        }
    }

    #[test]
    fn plan_claim_advances_once_and_can_be_paused() {
        let root = tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let created = crate::chat::command(
            root.path(),
            &json!({
                "op":"put_session", "kind":"agent", "title":"定时学习",
                "persona_id":"default", "isolated":true
            }),
        )
        .unwrap();
        let sid = created["id"].as_str().unwrap();
        crate::chat::command(root.path(), &json!({
            "op":"add_plan", "session_id":sid, "task":"阅读公开网页并整理来源", "minutes":5, "delay":0
        })).unwrap();
        let list =
            crate::chat::command(root.path(), &json!({"op":"plans","session_id":sid})).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        let claim = crate::chat::command(root.path(), &json!({"op":"claim_plan"})).unwrap();
        assert_eq!(claim["session_id"], sid);
        assert!(
            crate::chat::command(root.path(), &json!({"op":"claim_plan"}))
                .unwrap()
                .is_null()
        );
        let id = list[0]["id"].as_str().unwrap();
        crate::chat::command(
            root.path(),
            &json!({
                "op":"change_plan", "session_id":sid, "id":id, "action":"pause"
            }),
        )
        .unwrap();
        let list =
            crate::chat::command(root.path(), &json!({"op":"plans","session_id":sid})).unwrap();
        assert_eq!(list[0]["enabled"], false);
    }
}
