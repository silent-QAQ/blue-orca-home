//! v1 is a JSON array framed one record per line. SHA-256 covers the exact
//! header and record bytes. Integrity checks never substitute for input validation.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::types::{Value as Sql, ValueRef};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, BufWriter, Write},
};

// Dependency order. No app settings, credentials, approval state, raw tool inputs,
// request/response blobs, plugin code, or external delivery instructions.
const TABLES: &[(&str, &str)] = &[
    (
        "providers",
        "id,name,protocol,base_url,timeout_seconds,revision,created_at,updated_at",
    ),
    ("models", "id,provider_id,name"),
    ("model_bindings", "role,model_id,priority"),
    ("personas", "id,name,prompt,revision"),
    (
        "sessions",
        "id,title,created_at,updated_at,current_persona_id,deleted_at,isolated",
    ),
    (
        "messages",
        "id,session_id,seq,ts,timezone,type,role,text,name,ok,persona_id,persona_name,persona_revision,transient,excluded,turn_id,reasoning,pinned,sender,memory_origin,has_image,image_description",
    ),
    ("facts", "id,session_id,text,revision,updated_at"),
    (
        "fact_history",
        "fact_id,session_id,text,revision,updated_at",
    ),
    (
        "fact_writes",
        "session_id,turn_id,fact_id,operation,created_at",
    ),
    (
        "diaries",
        "id,session_id,persona_id,body,first_seq,last_seq,valid,created_at",
    ),
    ("diary_sources", "diary_id,message_id"),
];
const LINE: u64 = 8 * 1024 * 1024;
const CHUNK: usize = 48 * 1024;
const START: &[u8] = b"[\n";

struct Writer {
    out: BufWriter<File>,
    hash: Sha256,
    size: u64,
}
impl Writer {
    fn record(&mut self, value: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&value).map_err(|_| Invalid)?;
        line.extend_from_slice(b",\n");
        self.size += line.len() as u64;
        if line.len() as u64 > LINE || self.size > MAX - 4096 {
            return Err(Limit);
        }
        self.out.write_all(&line)?;
        self.hash.update(&line);
        Ok(())
    }
}

pub(super) fn save(db: &Connection, dir: &Path, out: File, preferences: &[Value]) -> Result<Value> {
    let mut writer = Writer {
        out: BufWriter::new(out),
        hash: Sha256::new(),
        size: 0,
    };
    writer.out.write_all(START)?;
    let time: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    writer.record(json!(["blue-orca-home", 1, crate::MIGRATIONS.len(), time]))?;
    let mut counts = json!({});
    let mut expired = 0usize;
    let files = media::files(dir)?;
    for &(name, columns) in TABLES {
        let mut stmt = db.prepare(&format!("SELECT {columns} FROM {name} ORDER BY rowid"))?;
        let width = stmt.column_count();
        let mut rows = stmt.query([])?;
        let mut total = 0;
        while let Some(row) = rows.next()? {
            let mut record = vec![Value::from(name)];
            for i in 0..width {
                record.push(match row.get_ref(i)? {
                    ValueRef::Integer(v) => Value::from(v),
                    ValueRef::Null => Value::Null,
                    ValueRef::Text(v) => Value::from(std::str::from_utf8(v).map_err(|_| Invalid)?),
                    _ => return Err(Invalid),
                });
            }
            if name == "sessions" && record[5].is_null() {
                record[5] = "default".into();
            }
            if name == "messages"
                && let Some(text) = record[8].as_str()
            {
                // The bounded voice cache may already have evicted old clips.
                let rewritten = media::markers(text, |voice, id| {
                    media::limit(id)?;
                    if voice != id.starts_with("media/tts/voice/") {
                        return Err(Error::Media);
                    }
                    if !files.contains(id) {
                        if !voice {
                            return Err(Error::Media);
                        }
                        expired += 1;
                        return Ok("[语音已过期]".to_owned());
                    }
                    Ok(format!("[[{}:{id}]]", if voice { "voice" } else { "img" }))
                })?;
                record[8] = rewritten.into();
            }
            writer.record(Value::Array(record))?;
            total += 1;
        }
        counts[name] = Value::from(total);
    }
    writer.record(json!([
        "memory_policy",
        crate::chat::memory::portable(db).ok_or(Invalid)?
    ]))?;
    let mut stmt = db.prepare(
        "SELECT m.id,a.key,a.value FROM models m JOIN app_settings a
        ON a.key IN ('model_profile:'||m.id,'model_compatibility:'||m.id) ORDER BY m.id,a.key",
    )?;
    let mut settings = stmt.query([])?;
    let mut total = 0;
    while let Some(row) = settings.next()? {
        let key: String = row.get(1)?;
        let kind = key.split_once(':').ok_or(Invalid)?.0;
        let data = crate::chat::compatibility::portable(kind, row.get(2)?).ok_or(Invalid)?;
        writer.record(json!([
            "model_options",
            kind,
            row.get::<_, String>(0)?,
            data
        ]))?;
        total += 1;
    }
    counts["model_options"] = json!(total);
    if preferences.len() > 128 {
        return Err(Limit);
    }
    let mut preference_bytes = 2;
    for row in preferences {
        preferences::validate(row)?;
        let serialized = row.to_string();
        preference_bytes += serialized.len() + 1;
        if preference_bytes > 2 * 1024 * 1024 {
            return Err(Limit);
        }
        writer.record(json!(["plugin_preferences", serialized]))?;
    }
    counts["plugin_preferences"] = preferences.len().into();
    if expired > 0 {
        counts["expired_voice"] = expired.into();
    }
    counts["media"] = files.len().into();
    for id in files {
        let bytes = read_limited(dir, &id, media::limit(&id)?)?;
        media::validate(&id, &bytes)?;
        writer.record(json!(["media", id, bytes.len()]))?;
        for block in bytes.chunks(CHUNK) {
            writer.record(json!(["bytes", STANDARD.encode(block)]))?;
        }
    }
    let digest = format!("{:x}", writer.hash.finalize());
    writeln!(writer.out, "{}", json!(["end", digest]))?;
    writer.out.write_all(b"]\n")?;
    writer.out.flush()?;
    writer.out.get_ref().sync_all()?;
    Ok(counts)
}

struct Reader {
    input: BufReader<io::Take<File>>,
    hash: Sha256,
}
impl Reader {
    fn line(&mut self, limit: u64) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.input
            .by_ref()
            .take(limit + 1)
            .read_until(b'\n', &mut buf)?;
        if buf.len() as u64 > limit {
            return Err(Limit);
        }
        Ok(buf)
    }
    fn record(&mut self, limit: u64) -> Result<Option<Vec<Value>>> {
        let line = self.line(limit)?;
        if let Some(bytes) = line.strip_suffix(b",\n") {
            self.hash.update(&line);
            // A small tuple of primitive values only. Bound container allocations
            // before parsing a hostile line full of empty arrays or tiny numbers.
            let (mut quoted, mut escaped, mut separators) = (false, false, 0);
            for (i, &b) in bytes.iter().enumerate() {
                if escaped {
                    escaped = false;
                } else if quoted && b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    quoted = !quoted;
                } else if !quoted && i != 0 {
                    if b == b'[' || b == b'{' {
                        return Err(Invalid);
                    }
                    if b == b',' {
                        separators += 1;
                        if separators > 32 {
                            return Err(Invalid);
                        }
                    }
                }
            }
            let values: Vec<Value> = serde_json::from_slice(bytes).map_err(|_| Invalid)?;
            return Ok(Some(values));
        }
        let digest = format!("{:x}", self.hash.clone().finalize());
        if line != format!("{}\n", json!(["end", digest])).as_bytes()
            || self.line(2)? != b"]\n"
            || !self.line(1)?.is_empty()
        {
            return Err(Invalid);
        }
        Ok(None)
    }
}

fn bind(column: &str, value: Value) -> Result<Sql> {
    let numeric = matches!(
        column,
        "revision"
            | "seq"
            | "first_seq"
            | "last_seq"
            | "timeout_seconds"
            | "isolated"
            | "priority"
            | "pinned"
            | "excluded"
            | "transient"
            | "ok"
            | "valid"
            | "has_image"
    );
    match value {
        Value::Null => Ok(Sql::Null),
        Value::String(s) if !numeric && !s.contains('\0') => {
            if (column == "id" || column.ends_with("_id"))
                && (s.is_empty()
                    || s.len() > 256
                    || s.chars().any(|c| c.is_control() || c.is_whitespace()))
            {
                return Err(Invalid);
            }
            Ok(Sql::Text(s))
        }
        Value::Number(n) if numeric => {
            let n = n
                .as_i64()
                .filter(|v| (0..i64::MAX).contains(v))
                .ok_or(Invalid)?;
            if matches!(column, "ok" | "excluded" | "transient") && n > 1 {
                return Err(Invalid);
            }
            Ok(Sql::Integer(n))
        }
        _ => Err(Invalid),
    }
}

pub(super) fn restore(
    db: &Connection,
    dir: &Path,
    file: File,
    added: &mut media::Additions,
    rollback: bool,
) -> Result<Value> {
    if file.metadata()?.len() > MAX {
        return Err(Limit);
    }
    let mut reader = Reader {
        input: BufReader::new(file.take(MAX + 1)),
        hash: Sha256::new(),
    };
    if reader.line(2)? != START {
        return Err(Invalid);
    }
    let header = reader.record(256)?.ok_or(Invalid)?;
    if header.len() != 4
        || header[0] != "blue-orca-home"
        || header[1] != 1
        || !header[2]
            .as_u64()
            .is_some_and(|v| matches!(v, 5 | 6 | 8 | 17) || v == crate::MIGRATIONS.len() as u64)
        || header[3].as_i64().is_none()
    {
        return Err(Invalid);
    }
    let mut current = reader.record(LINE)?;
    let mut counts = json!({});
    for &(name, columns) in TABLES {
        let version = header[2].as_u64();
        let columns = if name == "messages" && version != Some(crate::MIGRATIONS.len() as u64) {
            columns.trim_end_matches(",has_image,image_description")
        } else {
            columns
        };
        let columns = match (version, name) {
            (Some(5), "model_bindings") => "role,model_id",
            (Some(5), "messages") => columns.trim_end_matches(",sender,memory_origin"),
            (Some(6), "messages") => columns.trim_end_matches(",memory_origin"),
            _ => columns,
        };
        let fields: Vec<_> = columns.split(',').collect();
        let placeholders = vec!["?"; fields.len()].join(",");
        let sql = if name == "providers" {
            format!("INSERT INTO providers({columns},enabled) VALUES({placeholders},0)")
        } else {
            format!("INSERT INTO {name}({columns}) VALUES({placeholders})")
        };
        let mut insert = db.prepare(&sql)?;
        let mut total = 0;
        while current
            .as_ref()
            .and_then(|v| v.first())
            .and_then(Value::as_str)
            == Some(name)
        {
            let values = current.take().ok_or(Invalid)?;
            if values.len() != fields.len() + 1 {
                return Err(Invalid);
            }
            let args = fields
                .iter()
                .zip(values.into_iter().skip(1))
                .map(|(k, v)| bind(k, v))
                .collect::<Result<Vec<_>>>()?;
            insert.execute(rusqlite::params_from_iter(args))?;
            total += 1;
            current = reader.record(LINE)?;
        }
        if db.query_row(&format!("SELECT count(*) FROM {name}"), [], |r| {
            r.get::<_, i64>(0)
        })? != total
        {
            return Err(Invalid);
        }
        counts[name] = Value::from(total);
    }
    if header[2].as_u64().ok_or(Invalid)? >= 7 {
        let row = current.take().ok_or(Invalid)?;
        if row.len() != 2 || row[0] != "memory_policy" {
            return Err(Invalid);
        }
        crate::chat::memory::restore(db, Some(row[1].as_str().ok_or(Invalid)?), rollback)
            .ok_or(Invalid)?;
        current = reader.record(LINE)?;
    } else {
        db.execute("UPDATE messages SET memory_origin='unknown' WHERE turn_id IS NULL AND session_id NOT LIKE 'onebot:%'",[])?;
        crate::chat::memory::restore(db, None, rollback).ok_or(Invalid)?;
    }
    let mut total = 0;
    while current
        .as_ref()
        .and_then(|v| v.first())
        .is_some_and(|v| v == "model_options")
    {
        let row = current.take().ok_or(Invalid)?;
        if row.len() != 4 || header[2].as_u64().is_none_or(|version| version < 7) {
            return Err(Invalid);
        }
        let kind = row[1].as_str().ok_or(Invalid)?;
        let id = row[2].as_str().ok_or(Invalid)?;
        let data =
            crate::chat::compatibility::portable(kind, row[3].as_str().ok_or(Invalid)?.into())
                .ok_or(Invalid)?;
        if db.execute(
            "INSERT INTO app_settings(key,value) SELECT ?||':'||id,? FROM models WHERE id=?",
            params![kind, data, id],
        )? != 1
        {
            return Err(Invalid);
        }
        total += 1;
        current = reader.record(LINE)?;
    }
    counts["model_options"] = json!(total);
    if header[2] == 8 {
        // Backup rows are checked before removing the retired provider and its models.
        db.execute_batch(include_str!("../../migrations/retire_relay_provider.sql"))?;
        for name in ["providers", "models", "model_bindings"] {
            let remaining: i64 =
                db.query_row(&format!("SELECT count(*) FROM {name}"), [], |row| {
                    row.get(0)
                })?;
            counts[name] = remaining.into();
        }
        let options: i64 = db.query_row(
            "SELECT count(*) FROM app_settings
             WHERE key GLOB 'model_profile:*' OR key GLOB 'model_compatibility:*'",
            [],
            |row| row.get(0),
        )?;
        counts["model_options"] = options.into();
    }
    let mut staged = Vec::new();
    let mut ids = BTreeSet::new();
    while current
        .as_ref()
        .is_some_and(|line| line.first().is_some_and(|tag| tag == "plugin_preferences"))
    {
        let row = current.take().ok_or(Invalid)?;
        if row.len() != 2 || staged.len() >= 128 {
            return Err(Invalid);
        }
        let raw = row[1]
            .as_str()
            .filter(|s| s.len() <= 65536)
            .ok_or(Invalid)?;
        let prefs: Value = serde_json::from_str(raw).map_err(|_| Invalid)?;
        preferences::validate(&prefs)?;
        if !ids.insert(prefs["id"].as_str().ok_or(Invalid)?.to_owned()) {
            return Err(Invalid);
        }
        staged.push(prefs);
        current = reader.record(160_000)?;
    }
    preferences::store(db, &staged)?;
    counts["plugin_preferences"] = staged.len().into();
    let mut files = BTreeSet::new();
    while let Some(row) = current {
        if row.len() != 3 || row[0] != "media" {
            return Err(Invalid);
        }
        let id = row[1].as_str().ok_or(Invalid)?;
        let len = row[2].as_u64().ok_or(Invalid)?;
        if len == 0
            || len > media::limit(id)?
            || files.len() >= media::MAX_FILES
            || !files.insert(id.to_owned())
        {
            return Err(Error::Media);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        while bytes.len() < len as usize {
            let chunk = reader.record(66_000)?.ok_or(Invalid)?;
            if chunk.len() != 2 || chunk[0] != "bytes" {
                return Err(Invalid);
            }
            let data = STANDARD
                .decode(chunk[1].as_str().ok_or(Invalid)?)
                .map_err(|_| Invalid)?;
            if data.len() != CHUNK.min(len as usize - bytes.len()) {
                return Err(Invalid);
            }
            bytes.extend_from_slice(&data);
        }
        added.install(dir, id, &bytes)?;
        current = reader.record(512)?;
    }
    counts["media"] = files.len().into();
    let mut stmt = db.prepare("SELECT text FROM messages WHERE text IS NOT NULL")?;
    for text in stmt.query_map([], |r| r.get::<_, String>(0))? {
        media::check_markers(&text?, &files)?;
    }
    Ok(counts)
}
