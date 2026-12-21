use super::{ChatResult, Connection, INVALID, Input, Value, json, params, string, token};

const SELECT_MODELS: &str = "SELECT m.id,m.provider_id,m.name,s.value,
    (SELECT profile.value FROM app_settings profile WHERE profile.key='model_profile:' || m.id)
    FROM models m JOIN providers p ON p.id=m.provider_id
    LEFT JOIN app_settings s ON s.key='model_compatibility:' || m.id
    WHERE p.enabled=1";

// Keep these limits and reserved message keys in sync with bo-llm::message::field.
fn field<'a>(config: &'a Value, key: &str) -> ChatResult<&'a str> {
    let path = match &config[key] {
        Value::Null => return Ok(""),
        Value::String(s) if s.is_empty() => return Ok(""),
        Value::String(s) => s.as_str(),
        _ => return Err(INVALID),
    };
    if path.len() > 128
        || path.split('.').count() > 8
        || (key == "request_field" && path.contains('.'))
        || path.split('.').any(|part| {
            part.is_empty()
                || matches!(part, "__proto__" | "constructor" | "prototype")
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    {
        return Err(Input(
            "字段名仅支持英文字母、数字和下划线，读取路径最多 8 层，回传字段只允许一层，最长 128 字符",
        ));
    }
    if matches!(
        path.split('.').next(),
        Some(
            "role"
                | "content"
                | "tool_calls"
                | "tool_call_id"
                | "name"
                | "function_call"
                | "reasoning_tokens"
        )
    ) {
        return Err(Input("思考字段与消息保留字段冲突，请换用其他名称"));
    }
    Ok(path)
}

fn normalize(config: &Value) -> ChatResult<Value> {
    if config.is_null() {
        return Ok(Value::Null);
    }
    let fields = config.as_object().ok_or(INVALID)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "response_field" | "request_field" | "fill_missing"
        )
    }) {
        return Err(Input("未知的思考兼容选项"));
    }
    let response = field(config, "response_field")?;
    let request = field(config, "request_field")?;
    let fill = match fields.get("fill_missing") {
        None => false,
        Some(value) => value.as_bool().ok_or(INVALID)?,
    };
    if response.is_empty() && request.is_empty() && !fill {
        return Ok(Value::Null);
    }
    Ok(json!({"response_field":response, "request_field":request, "fill_missing":fill}))
}

fn decode(raw: Option<String>) -> ChatResult<(i64, Value)> {
    let Some(raw) = raw else {
        return Ok((0, Value::Null));
    };
    let saved: Value = serde_json::from_str(&raw).map_err(|_| Input("模型思考兼容设置无法读取"))?;
    let revision = saved["revision"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or(INVALID)?;
    Ok((revision, normalize(saved.get("config").ok_or(INVALID)?)?))
}

fn decode_profile(raw: Option<String>) -> ChatResult<(i64, Value)> {
    let Some(raw) = raw else {
        return Ok((0, Value::Null));
    };
    let saved: Value = serde_json::from_str(&raw).map_err(|_| Input("模型配置无法读取"))?;
    let revision = saved["revision"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or(INVALID)?;
    let profile = saved.get("profile").cloned().ok_or(INVALID)?;
    validate_profile(&profile)?;
    Ok((revision, profile))
}

pub(crate) fn portable(kind: &str, raw: String) -> Option<String> {
    if raw.len() > 8192 {
        return None;
    }
    let (revision, key, value) = match kind {
        "model_profile" => {
            let (rev, v) = decode_profile(Some(raw)).ok()?;
            (rev, "profile", v)
        }
        "model_compatibility" => {
            let (rev, v) = decode(Some(raw)).ok()?;
            (rev, "config", v)
        }
        _ => return None,
    };
    Some(json!({"revision":revision,(key):value}).to_string())
}

fn validate_profile(profile: &Value) -> ChatResult<()> {
    let fields = profile.as_object().ok_or(INVALID)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "context_tokens" | "thinking" | "reasoning_effort"
        )
    }) {
        return Err(Input("未知的模型配置选项"));
    }
    if let Some(value) = fields.get("context_tokens")
        && !value
            .as_u64()
            .is_some_and(|n| (1024..=2097152).contains(&n))
    {
        return Err(Input("模型上下文必须为 1024～2097152 Token"));
    }
    if let Some(value) = fields.get("thinking")
        && !value.is_null()
        && !value.is_boolean()
    {
        return Err(INVALID);
    }
    if let Some(value) = fields.get("reasoning_effort")
        && !matches!(
            value.as_str(),
            Some("" | "low" | "medium" | "high" | "minimal")
        )
    {
        return Err(Input("不支持此思考等级"));
    }
    Ok(())
}

pub(super) fn profile_command(db: &Connection, req: &Value) -> ChatResult<Value> {
    let id = token(req, "model_id")?;
    let mut stmt = db.prepare(&format!("{SELECT_MODELS} AND m.id=?"))?;
    let mut rows = stmt.query([id])?;
    let row = rows
        .next()?
        .ok_or(Input("连接或模型不存在，或连接已禁用"))?;
    let (revision, current) = decode_profile(row.get(4)?)?;
    drop(rows);
    match req.get("profile") {
        None => Ok(json!({"model_id":id,"revision":revision,"profile":current})),
        Some(profile) => {
            validate_profile(profile)?;
            if req["expected_revision"].as_i64() != Some(revision) {
                return Err(Input("模型配置已更改，请重新打开后再保存"));
            }
            let revision = revision.checked_add(1).ok_or(INVALID)?;
            db.execute(
                "INSERT INTO app_settings(key,value) VALUES('model_profile:' || ?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![
                    id,
                    json!({"revision":revision,"profile":profile}).to_string()
                ],
            )?;
            Ok(json!({"model_id":id,"revision":revision,"profile":profile}))
        }
    }
}

pub(super) fn models(db: &Connection) -> ChatResult<Vec<Value>> {
    // Provider and model deletion clean up their own settings in the same transaction.
    let mut stmt = db.prepare(&format!("{SELECT_MODELS} ORDER BY m.rowid DESC"))?;
    let mut rows = stmt.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let (revision, config) = decode(row.get(3)?)?;
        let (profile_revision, profile) = decode_profile(row.get(4)?)?;
        result.push(json!({
            "id":string(row,0)?, "provider_id":string(row,1)?, "name":string(row,2)?,
            "compatibility_revision":revision, "reasoning_compatibility":config,
            "profile_revision":profile_revision, "profile":profile
        }));
    }
    Ok(result)
}

pub(super) fn command(db: &Connection, req: &Value) -> ChatResult<Value> {
    let id = token(req, "model_id")?;
    let mut stmt = db.prepare(&format!("{SELECT_MODELS} AND m.id=?"))?;
    let mut rows = stmt.query([id])?;
    let row = rows
        .next()?
        .ok_or(Input("连接或模型不存在，或连接已禁用"))?;
    let (mut revision, mut config) = decode(row.get(3)?)?;
    drop(rows);
    match (
        req.get("expected_revision"),
        req.get("reasoning_compatibility"),
    ) {
        (None, None) => (),
        (Some(expected), Some(value)) => {
            // The enclosing IMMEDIATE transaction serializes compare-and-write. Keep a
            // revision even for a reset so a stale editor cannot undo it silently.
            if expected.as_i64().ok_or(INVALID)? != revision {
                return Err(Input("思考兼容设置已更改，请重新打开后再保存"));
            }
            config = normalize(value)?;
            revision = revision.checked_add(1).ok_or(INVALID)?;
            let saved = json!({"revision":revision, "config":config});
            db.execute(
                "INSERT INTO app_settings(key,value) VALUES('model_compatibility:' || ?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![id, saved.to_string()],
            )?;
        }
        _ => return Err(INVALID),
    }
    Ok(json!({"model_id":id, "compatibility_revision":revision, "reasoning_compatibility":config}))
}
