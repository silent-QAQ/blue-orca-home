//! Local OneBot journal. Only the transport may reserve a turn or acknowledge it.
use super::*;

fn write<T>(dir: &Path, f: impl FnOnce(&Connection) -> ChatResult<T>) -> Result<T, String> {
    let run = || -> ChatResult<T> {
        let mut db = crate::open(dir)?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    };
    run().map_err(|err| err.to_string())
}

pub struct Incoming<'a> {
    pub source: &'a str,
    pub sender: u64,
    pub external_id: i64,
    pub digest: &'a [u8],
    pub text: &'a str,
    pub managed: bool,
}

fn has_receipt(db: &Connection, digest: &[u8]) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM delivery_receipts WHERE digest=?1 UNION ALL SELECT 1 FROM segment_seen WHERE digest=?1)",
        [digest],
        |r| r.get(0),
    )
}

/// Read-only shortcut before media processing. Only receive can reserve a turn.
pub fn already_received(dir: &Path, digest: &[u8]) -> Result<bool, String> {
    let db = crate::open(dir).map_err(|e| e.to_string())?;
    has_receipt(&db, digest).map_err(|_| "读取渠道回执失败".to_owned())
}

pub fn receive(dir: &Path, event: Incoming<'_>) -> Result<Option<(u64, String, bool)>, String> {
    receive_segment(dir, event, &[])
}

/// Reserve all members together. Only the last member owns a sendable receipt.
pub fn receive_segment(
    dir: &Path,
    event: Incoming<'_>,
    earlier: &[[u8; 32]],
) -> Result<Option<(u64, String, bool)>, String> {
    receive_media_segment(dir, event, earlier, false)
}

pub fn receive_media_segment(
    dir: &Path,
    event: Incoming<'_>,
    earlier: &[[u8; 32]],
    has_image: bool,
) -> Result<Option<(u64, String, bool)>, String> {
    write(dir, |db| {
        for digest in earlier {
            if has_receipt(db, digest)? {
                return Ok(None);
            }
        }
        if has_receipt(db, event.digest)? {
            return Ok(None);
        }
        let sid = event.source;
        let sender = event.sender.to_string();
        let turn = new_id(db)?;
        let mut archived = false;
        let mut persona = String::new();
        let mut revision = 0;
        if event.managed {
            db.execute("INSERT OR IGNORE INTO sessions(id,title,current_persona_id,isolated) VALUES(?1,?1,'default',1)",[sid])?;
            let s = match Session::load(db, sid) {
                Ok(s) => s,
                Err(Input(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            archived = memory::archive_sender(db, sid, Some(&sender))?;
            persona = s.persona;
            revision = s.revision;
        }
        db.execute("INSERT INTO delivery_receipts(digest,session_id,turn_id,persona,revision,sender,archived,status,reason)
            VALUES(?,?,?,?,?,?,?,'generating','正在生成')",
            params![event.digest,sid,turn,persona,revision,sender,archived])?;
        let id = db.last_insert_rowid();
        for digest in earlier {
            db.execute("INSERT INTO segment_seen(digest) VALUES(?)", [&digest[..]])?;
        }
        if !earlier.is_empty() {
            db.execute("DELETE FROM segment_seen WHERE rowid <= (SELECT rowid FROM segment_seen ORDER BY rowid DESC LIMIT 1 OFFSET 8192)", [])?;
        }
        if archived {
            let seq = super::next_seq(db, sid)?;
            db.execute("INSERT INTO messages(id,session_id,seq,type,role,text,persona_id,persona_name,persona_revision,turn_id,sender,external_message_id,delivery_id,has_image)
                SELECT lower(hex(randomblob(16))),?,?,'message','user',?,id,name,revision,?,?,?,?,? FROM personas WHERE id=?",
                params![sid,seq,event.text,turn,sender,event.external_id.to_string(),id.to_string(),has_image,persona])?;
            db.execute(
                "UPDATE sessions SET updated_at=CURRENT_TIMESTAMP WHERE id=?",
                [sid],
            )?;
        }
        // Keep at most the visible retry window and a bounded deduplication window.
        db.execute("UPDATE delivery_receipts SET candidate=NULL,voice=NULL WHERE id<=?-32 AND candidate IS NOT NULL",[id])?;
        db.execute("DELETE FROM delivery_receipts WHERE id<=?-8192", [id])?;
        Ok(Some((id as u64, turn, archived || !event.managed)))
    })
}

/// Durably cross the sending boundary before touching the socket. A crashed
/// sender must never look like a retryable refusal on the next launch.
pub fn sending(dir: &Path, id: u64, fallback: bool) -> Result<bool, String> {
    write(dir, |db| {
        let n = db.execute("UPDATE delivery_receipts SET status='sending',reason='正在发送',candidate=NULL,voice=NULL,
            updated_at=CURRENT_TIMESTAMP WHERE id=? AND ((?2=0 AND (status='generating' OR
              (status='delivery_failure' AND (persona='' OR candidate IS NOT NULL)))) OR (?2=1 AND status='sending'))
            AND (persona='' OR EXISTS(SELECT 1 FROM sessions s JOIN personas p ON p.id=s.current_persona_id
            WHERE s.id=delivery_receipts.session_id AND s.deleted_at IS NULL AND p.id=delivery_receipts.persona
            AND p.revision=delivery_receipts.revision))",params![id,fallback])?;
        Ok(n == 1)
    })
}

/// Return whether the transport can retain a manual retry in memory. Private
/// one-turn replies must leave neither an on-disk nor an in-memory outbox.
pub fn finish(
    dir: &Path,
    id: u64,
    status: &str,
    reason: &str,
    body: Option<&str>,
    voice: Option<&str>,
) -> Result<bool, String> {
    finish_with_image_description(dir, id, status, reason, body, voice, None)
}

pub fn finish_with_image_description(
    dir: &Path,
    id: u64,
    status: &str,
    reason: &str,
    body: Option<&str>,
    voice: Option<&str>,
    description: Option<&str>,
) -> Result<bool, String> {
    write(dir, |db| {
        let (prior,archive,sid,sender,managed):(String,bool,String,String,bool) = db.query_row(
            "SELECT status,archived,session_id,sender,persona<>'' FROM delivery_receipts WHERE id=?",[id],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        if prior == status && status == "sent" {
            return Ok(false);
        }
        if !matches!(
            prior.as_str(),
            "generating" | "sending" | "delivery_failure"
        ) || !matches!(
            status,
            "sent" | "delivery_failure" | "generated_failure" | "uncertain"
        ) || (status == "sent" && prior != "sending")
        {
            return Err(INVALID);
        }
        let keep = archive && memory::archive_sender(db, &sid, Some(&sender))?;
        if keep && status == "sent" {
            let answer = body.ok_or(INVALID)?;
            if db.execute("INSERT INTO messages(id,session_id,seq,type,role,text,persona_id,persona_name,persona_revision,turn_id,sender,delivery_id)
                SELECT lower(hex(randomblob(16))),m.session_id,m.seq+1,'message','assistant',?,m.persona_id,m.persona_name,m.persona_revision,m.turn_id,m.sender,m.delivery_id
                FROM messages m JOIN delivery_receipts d ON d.turn_id=m.turn_id AND m.session_id=d.session_id
                WHERE d.id=? AND m.role='user'",params![answer,id])? != 1 { return Err(INVALID); }
            if let Some(description) = description.map(str::trim).filter(|s| {
                !s.is_empty() && !s.chars().any(char::is_control) && s.chars().count() <= 600
            }) && memory::channel_image_memory(db, &sid, &sender)?
            {
                db.execute("UPDATE messages SET image_description=?1
                    WHERE session_id=?2 AND delivery_id=CAST(?3 AS TEXT) AND role='user'
                    AND has_image=1 AND transient=0 AND excluded=0
                    AND EXISTS(SELECT 1 FROM sessions s JOIN personas p ON p.id=s.current_persona_id
                        WHERE s.id=messages.session_id AND s.deleted_at IS NULL AND p.id=messages.persona_id
                        AND CAST(p.revision AS TEXT)=messages.persona_revision)",
                    params![description,sid,id])?;
            }
            db.execute(
                "UPDATE sessions SET updated_at=CURRENT_TIMESTAMP WHERE id=?",
                [&sid],
            )?;
        }
        let retry = keep && status == "delivery_failure";
        db.execute("UPDATE delivery_receipts SET status=?,reason=?,candidate=?,voice=?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
            params![status,reason,body.filter(|_|retry),voice.filter(|_|retry),id])?;
        Ok(status == "delivery_failure" && body.is_some() && (!managed || keep))
    })
}

pub struct Receipt {
    pub id: u64,
    pub source: String,
    pub status: String,
    pub reason: String,
    pub candidate: Option<String>,
    pub voice: Option<String>,
}

pub fn recover(dir: &Path) -> Result<Vec<Receipt>, String> {
    write(dir, |db| {
        db.execute_batch(
            "UPDATE delivery_receipts SET status='uncertain',reason='发送中断，请核实送达情况'
            WHERE status='sending';
            UPDATE delivery_receipts SET status='generated_failure',reason='生成中断，未发送'
            WHERE status='generating';",
        )?;
        load(db, true)
    })
}

pub fn stopped(dir: &Path) -> Result<Vec<Receipt>, String> {
    let db = crate::open(dir).map_err(|e| e.to_string())?;
    load(&db, false).map_err(|e| e.to_string())
}

fn load(db: &Connection, active: bool) -> ChatResult<Vec<Receipt>> {
    let mut stmt = db.prepare("SELECT id,session_id,
            CASE status WHEN 'generating' THEN 'generated_failure' WHEN 'sending' THEN 'uncertain' ELSE status END,
            CASE status WHEN 'generating' THEN '生成中断，未发送' WHEN 'sending' THEN '发送中断，请核实送达情况' ELSE reason END,
            CASE WHEN ?1 THEN candidate END,CASE WHEN ?1 THEN voice END
            FROM delivery_receipts ORDER BY id DESC LIMIT 32")?;
    Ok(stmt
        .query_map([active], |r| {
            Ok(Receipt {
                id: r.get(0)?,
                source: r.get(1)?,
                status: r.get(2)?,
                reason: r.get(3)?,
                candidate: r.get(4)?,
                voice: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
