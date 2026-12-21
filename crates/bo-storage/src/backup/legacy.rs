//! Read only documented legacy data files. No plugin manifests, scripts or secrets.
use super::*;
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet};

struct Source<'a> {
    root: PathBuf,
    dir: &'a Path,
    added: &'a mut media::Additions,
    remaining: u64,
    missing: BTreeSet<String>,
    media: BTreeSet<String>,
    rejected: usize,
}
impl Source<'_> {
    fn read(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>> {
        match read_limited(&self.root, path, self.remaining.min(max)) {
            Ok(bytes) => {
                self.remaining -= bytes.len() as u64;
                Ok(Some(bytes))
            }
            Err(Error::File(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn text(&mut self, path: &str, max: u64) -> Result<Option<String>> {
        self.read(path, max)?
            .map(|v| String::from_utf8(v).map_err(|_| Invalid))
            .transpose()
    }
    fn json(&mut self, path: &str) -> Result<Value> {
        match self.read(path, 2 * 1024 * 1024)? {
            Some(v) => serde_json::from_slice(&v).map_err(|_| Invalid),
            None => Ok(Value::Null),
        }
    }
    fn names(&self, path: &str, dirs: bool) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        let folder = match checked(&self.root, path, false) {
            Err(Error::File(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(names),
            p => p?,
        };
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            if (dirs && ty.is_dir()) || (!dirs && ty.is_file()) {
                let name = entry.file_name().into_string().map_err(|_| Invalid)?;
                if component(&name) {
                    names.insert(name);
                }
            }
            if names.len() > media::MAX_FILES {
                return Err(Limit);
            }
        }
        Ok(names)
    }
    fn marker(&mut self, voice: bool, path: &str) -> Result<String> {
        let mapped = if voice {
            path.strip_prefix("plugins/tts/data/voice/")
                .map(|p| format!("media/tts/voice/{p}"))
        } else if let Some(p) = path.strip_prefix("memory/uploads/") {
            Some(format!("media/uploads/{p}"))
        } else {
            path.strip_prefix("plugins/image-gen/data/images/")
                .map(|p| format!("media/imagegen/images/{p}"))
        };
        let Some(id) = mapped.filter(|m| media::limit(m).is_ok()) else {
            self.rejected += 1;
            return Ok("[已忽略不安全的媒体引用]".into());
        };
        if !self.media.contains(&id) {
            if self.media.len() + self.missing.len() >= media::MAX_FILES {
                return Err(Limit);
            }
            match self.read(path, media::limit(&id)?) {
                Ok(Some(data)) => {
                    self.added.install(self.dir, &id, &data)?;
                    self.media.insert(id.clone());
                }
                Ok(None) => {
                    self.missing.insert(path.to_owned());
                    return Ok("[旧媒体缺失]".into());
                }
                Err(Error::Media) => {
                    self.rejected += 1;
                    return Ok("[已忽略不安全的媒体引用]".into());
                }
                Err(e) => return Err(e),
            }
        }
        Ok(format!("[[{}:{id}]]", if voice { "voice" } else { "img" }))
    }
}

fn token(s: &str) -> Result<&str> {
    if !component(s) {
        return Err(Invalid);
    }
    Ok(s)
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .ok_or(Invalid)
}
fn entries(v: &Value) -> Result<Vec<(&str, &Value)>> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Object(m) => m.iter().map(|(k, v)| Ok((token(k)?, v))).collect(),
        Value::Array(a) => a.iter().map(|v| Ok((token(text(v, "id")?)?, v))).collect(),
        _ => Err(Invalid),
    }
}

fn configuration(db: &Connection, src: &mut Source<'_>, report: &mut Value) -> Result<()> {
    let cfg = src.json("config/config.json")?;
    let mut providers = BTreeSet::new();
    let mut models = BTreeSet::new();
    for (id, p) in entries(&cfg["providers"])? {
        providers.insert(id);
        db.execute("INSERT INTO providers(id,name,protocol,base_url,timeout_seconds,enabled) VALUES(?,?,?,?,?,0)",
            params![id,p["name"].as_str().unwrap_or(id),p["protocol"].as_str().unwrap_or("openai-compatible"),text(p,"base_url")?,p["timeout_seconds"].as_i64().unwrap_or(60)])?;
        increment(report, "providers");
    }
    for (id, m) in entries(&cfg["models"])? {
        let provider = m["provider"]
            .as_str()
            .or_else(|| m["provider_id"].as_str())
            .ok_or(Invalid)?;
        if !providers.contains(provider) {
            return Err(Invalid);
        }
        models.insert(id);
        let name = m["model"]
            .as_str()
            .or_else(|| m["name"].as_str())
            .ok_or(Invalid)?;
        if name.trim().is_empty()
            || name.chars().count() > 256
            || name.chars().any(char::is_control)
        {
            return Err(Invalid);
        }
        db.execute(
            "INSERT INTO models(id,provider_id,name) VALUES(?,?,?)",
            [id, provider, name],
        )?;
        increment(report, "models");
    }
    for role in [
        "chat",
        "embedding",
        "rerank",
        "image",
        "stt",
        "tts",
        "vision",
        "diary",
        "search",
        "custom",
    ] {
        if let Some(id) = cfg["model_bindings"][role].as_str() {
            if !models.contains(id) {
                return Err(Invalid);
            }
            db.execute(
                "INSERT INTO model_bindings(role,model_id) VALUES(?,?) ON CONFLICT DO NOTHING",
                [role, id],
            )?;
        }
    }
    for (id, p) in entries(&cfg["personas"])? {
        let fallback = format!("memory/personas/{id}.md");
        let file = p["file"].as_str().unwrap_or(&fallback);
        if !file
            .strip_prefix("memory/personas/")
            .is_some_and(|s| component(s) && s.ends_with(".md"))
        {
            return Err(Error::Media);
        }
        let prompt = src.text(file, 65536)?.ok_or(Invalid)?;
        if prompt.trim().is_empty() {
            return Err(Invalid);
        }
        db.execute(
            "INSERT INTO personas(id,name,prompt) VALUES(?,?,?)",
            [
                persona_id(id).as_str(),
                p["name"].as_str().unwrap_or(id),
                &prompt,
            ],
        )?;
        increment(report, "personas");
    }
    Ok(())
}

fn increment(report: &mut Value, key: &str) {
    report[key] = Value::from(report[key].as_u64().unwrap_or_default() + 1);
}
fn persona_id(id: &str) -> String {
    format!("legacy-{id}")
}

fn events(
    db: &Connection,
    src: &mut Source<'_>,
    sid: &str,
    persona: &str,
    report: &mut Value,
) -> Result<()> {
    let folder = format!("memory/sessions/{sid}/episodes");
    let mut seq = 0i64;
    for name in src.names(&folder, false)? {
        if !name.ends_with(".jsonl") {
            continue;
        }
        let file = src
            .text(&format!("{folder}/{name}"), 16 * 1024 * 1024)?
            .ok_or(Invalid)?;
        for line in file.lines().filter(|s| !s.trim().is_empty()) {
            if line.len() > 2 * 1024 * 1024 {
                return Err(Limit);
            }
            let event: Value = serde_json::from_str(line).map_err(|_| Invalid)?;
            if event["session"].as_str().is_some_and(|s| s != sid) {
                return Err(Invalid);
            }
            let role = event["role"].as_str().unwrap_or("tool");
            let is_chat = event["type"] == "message"
                && matches!(role, "user" | "assistant")
                && name != "legacy.jsonl";
            let Some(raw) = event["text"]
                .as_str()
                .or_else(|| event["result"]["marker"].as_str())
            else {
                continue;
            };
            let body = media::markers(raw, |voice, path| src.marker(voice, path))?;
            if body.len() > 1_048_576 {
                return Err(Limit);
            }
            seq += 1;
            let fallback = format!("legacy-{sid}-{seq}");
            let id = event["id"].as_str().unwrap_or(&fallback);
            if id.len() > 256
                || id.is_empty()
                || id.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(Invalid);
            }
            let author = match event["persona_id"].as_str() {
                Some(id) => persona_id(token(id)?),
                None => persona.to_owned(),
            };
            let channel = event["channel"]
                .as_str()
                .or_else(|| event["origin"]["channel"].as_str());
            let sender = event
                .get("sender")
                .or_else(|| event["origin"].get("sender"))
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .filter(|id| *id > 0)
                .map(|id| id.to_string());
            let origin = match channel {
                Some("qq" | "onebot" | "onebot11" | "onebot-v11") if sender.is_some() => "qq",
                Some("web" | "app")
                    if sender.is_none()
                        && event["origin"]["channel"]
                            .as_str()
                            .is_none_or(|s| Some(s) == channel) =>
                {
                    "app"
                }
                _ => "unknown",
            };
            db.execute("INSERT INTO messages(id,session_id,seq,ts,timezone,type,role,text,persona_id,persona_name,persona_revision,excluded,memory_origin,sender,transient)
                VALUES(?,?,?,coalesce(?,CURRENT_TIMESTAMP),?,?,?,?,?,?,?,?,?,?,?)",params![id,sid,seq,event["ts"].as_str(),event["timezone"].as_str(),
                    if is_chat {"message"} else {"legacy"},role,body,author,event["persona_name"].as_str(),event["persona_revision"].as_str(),!is_chat||event["excluded"]==true,
                    origin,sender,event["transient"]==true])?;
            increment(report, "messages");
        }
    }
    Ok(())
}

fn knowledge(
    db: &Connection,
    src: &mut Source<'_>,
    sid: &str,
    persona: &str,
    report: &mut Value,
) -> Result<()> {
    let state = src.json(&format!("memory/sessions/{sid}/knowledge/state.json"))?;
    let facts = &state["local_facts"];
    if let Some(body) = facts["text"]
        .as_str()
        .or_else(|| facts.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let id = format!("legacy-fact-{sid}");
        let history = facts["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for (i, h) in history
            .iter()
            .enumerate()
            .skip(history.len().saturating_sub(20))
        {
            let value = h["text"].as_str().or_else(|| h.as_str()).ok_or(Invalid)?;
            db.execute("INSERT INTO fact_history(fact_id,session_id,text,revision,updated_at) VALUES(?,?,?,?,coalesce(?,CURRENT_TIMESTAMP))",params![id,sid,value,i+1,h["updated_at"].as_str()])?;
        }
        db.execute("INSERT INTO facts(id,session_id,text,revision,updated_at) VALUES(?,?,?,?,coalesce(?,CURRENT_TIMESTAMP))",params![id,sid,body,history.len()+1,facts["updated_at"].as_str()])?;
        increment(report, "facts");
    }
    for (id, d) in entries(&state["diaries"])? {
        let mut sources = BTreeMap::new();
        let ids = d["source_ids"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for item in ids {
            let key = item.as_str().ok_or(Invalid)?;
            if let Some(seq)=db.query_row("SELECT seq FROM messages WHERE session_id=? AND id=? AND type='message' AND excluded=0",[sid,key],|r|r.get::<_,i64>(0)).optional()? {
                sources.insert(key,seq);
            }
        }
        let valid = !sources.is_empty() && sources.len() == ids.len() && d["invalidated"] != true;
        db.execute("INSERT INTO diaries(id,session_id,persona_id,body,first_seq,last_seq,valid,created_at) VALUES(?,?,?,?,?,?,?,coalesce(?,CURRENT_TIMESTAMP))",
            params![id,sid,persona,text(d,"text")?,sources.values().min().copied().unwrap_or_default(),sources.values().max().copied().unwrap_or_default(),valid,d["created_at"].as_str()])?;
        for key in sources.keys() {
            db.execute(
                "INSERT INTO diary_sources(diary_id,message_id) VALUES(?,?)",
                [id, *key],
            )?;
        }
        increment(report, "diaries");
    }
    Ok(())
}

pub(super) fn import(
    db: &Connection,
    dir: &Path,
    added: &mut media::Additions,
    source: Option<&Path>,
) -> Result<Value> {
    let mut src = Source {
        root: match source {
            Some(path) => path.to_owned(),
            None => checked(dir, LEGACY, false)?,
        },
        dir,
        added,
        remaining: MAX,
        missing: BTreeSet::new(),
        media: BTreeSet::new(),
        rejected: 0,
    };
    let mut report = json!({"models":0,"providers":0,"personas":0,"sessions":0,"messages":0,"facts":0,"diaries":0});
    configuration(db, &mut src, &mut report)?;
    if let Some(body) = src
        .text("memory/facts.md", 1024 * 1024)?
        .filter(|s| !s.trim().is_empty())
    {
        db.execute(
            "INSERT INTO facts(id,text) VALUES('legacy-shared',?)",
            [body],
        )?;
        increment(&mut report, "facts");
    }
    let index = src.json("memory/index.json")?;
    let mut sessions = BTreeMap::new();
    for (sid, item) in entries(&index["sessions"])? {
        if sessions.insert(sid, item).is_some() {
            return Err(Invalid);
        }
    }
    let folders = src.names("memory/sessions", true)?;
    let no_index = Value::Null;
    for sid in &folders {
        sessions.entry(sid.as_str()).or_insert(&no_index);
    }
    for (sid, item) in sessions {
        let requested = item["current_persona_id"]
            .as_str()
            .or_else(|| item["persona_id"].as_str())
            .or_else(|| item["persona"].as_str())
            .map(persona_id);
        let persona = db
            .query_row("SELECT id FROM personas WHERE id=?", [requested], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .unwrap_or_else(|| "default".into());
        let title = item["title"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .unwrap_or(sid);
        db.execute("INSERT INTO sessions(id,title,current_persona_id,created_at,updated_at) VALUES(?,?,?,coalesce(?,CURRENT_TIMESTAMP),coalesce(?,CURRENT_TIMESTAMP))",params![sid,title,persona,item["created_at"].as_str(),item["updated_at"].as_str()])?;
        increment(&mut report, "sessions");
        events(db, &mut src, sid, &persona, &mut report)?;
        knowledge(db, &mut src, sid, &persona, &mut report)?;
    }
    if report.as_object().ok_or(Invalid)?.values().all(|v| v == 0) {
        return Err(Error::Empty);
    }
    report["media"] = src.media.len().into();
    report["missing_count"] = src.missing.len().into();
    report["missing"] = json!(src.missing.into_iter().take(50).collect::<Vec<_>>());
    report["rejected"] = src.rejected.into();
    Ok(report)
}
