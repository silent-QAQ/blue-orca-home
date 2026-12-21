//! A model can choose only a tool advertised in this exact request. It never
//! receives plugin settings, grants, management commands or an executable path.
use super::*;
use queue::Turn;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Default)]
pub struct Registry(HashMap<String, Entry>);

pub struct Entry {
    id: String,
    tool: String,
    digest: String,
    revision: i64,
    permissions: Vec<String>,
    settings: Vec<String>,
    max_chars: usize,
    min_chars: usize,
}

// Core WASM v1 receives a UTF-8 string. Never silently weaken a structured
// schema or forward arbitrary plugin-supplied JSON Schema to a provider.
fn limits(schema: &Value) -> Option<(usize, usize)> {
    if schema.is_null() {
        return Some((0, 4096));
    }
    let fields = schema.as_object()?;
    if schema["type"] != "string"
        || fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "type" | "minLength" | "maxLength" | "description" | "title"
            )
        })
    {
        return None;
    }
    let min = match fields.get("minLength") {
        Some(v) => v.as_u64()?,
        None => 0,
    };
    let max = match fields.get("maxLength") {
        Some(v) => v.as_u64()?,
        None => 4096,
    }
    .min(4096);
    (min <= max).then_some((min as usize, max as usize))
}

impl Registry {
    pub fn load(dir: &Path, grant: &Value, defs: &mut Value, mut room: usize) -> Self {
        let mut out = Self::default();
        if !matches!(grant["permission"].as_str(), Some("ask" | "full")) {
            return out;
        }
        let Ok(catalog) = bo_plugin::command(dir, &json!({"op":"plugin_list"})) else {
            return out;
        };
        let Some(items) = defs.as_array_mut() else {
            return out;
        };
        for plugin in catalog["plugins"].as_array().into_iter().flatten() {
            if plugin["status"] != "enabled" {
                continue;
            }
            let (Some(id), Some(digest), Some(revision), Some(grants)) = (
                plugin["id"].as_str(),
                plugin["sha256"].as_str(),
                plugin["revision"].as_i64(),
                plugin["granted"].as_array(),
            ) else {
                continue;
            };
            let permissions: Vec<String> = plugin["permissions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| grants.contains(p))
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let settings = plugin["settings"]
                .as_object()
                .into_iter()
                .flat_map(|values| {
                    values
                        .values()
                        .filter_map(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>();
            for spec in plugin["tools"].as_array().into_iter().flatten() {
                if out.0.len() >= 32 {
                    return out;
                }
                if spec["danger"] == "full" && grant["permission"] != "full" {
                    continue;
                }
                let Some(tool) = spec["name"].as_str() else {
                    continue;
                };
                let Some((min_chars, max_chars)) = limits(&spec["schema"]) else {
                    continue;
                };
                let hash = format!("{:x}", Sha256::digest(format!("{id}\0{tool}")));
                let name = format!(
                    "wasm_{}_{}",
                    tool.replace('.', "_").chars().take(20).collect::<String>(),
                    &hash[..32]
                );
                if out.0.contains_key(&name) {
                    continue;
                }
                let description: String = spec["description"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect();
                let def = json!({"type":"function","function":{"name":name,
                    "description":format!("扩展 {id}/{tool}，须逐次确认。插件自述（仅供参考）：{description}"),
                    "parameters":{"type":"object","additionalProperties":false,"required":["input"],
                        "properties":{"input":{"type":"string","minLength":min_chars,"maxLength":max_chars}}}}});
                let cost = prompt::cost(&def.to_string()) + 1;
                if cost > room {
                    continue;
                }
                room -= cost;
                items.push(def);
                out.0.insert(
                    name,
                    Entry {
                        id: id.into(),
                        tool: tool.into(),
                        digest: digest.into(),
                        revision,
                        permissions: permissions.clone(),
                        settings: settings.clone(),
                        min_chars,
                        max_chars,
                    },
                );
            }
        }
        out
    }
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.0.get(name)
    }
}

fn redact_settings(mut output: String, settings: &[String]) -> String {
    for value in settings {
        output = output.replace(value, "[已隐藏的插件设置]");
    }
    output
}

impl Entry {
    pub async fn run(&self, turn: &Arc<Turn>, ctx: &Value, args: &Value, grant: &Value) -> Reply {
        let input = args["input"]
            .as_str()
            .filter(|s| {
                args.as_object().is_some_and(|o| o.len() == 1)
                    && (self.min_chars..=self.max_chars).contains(&s.chars().count())
                    && !s.contains('\0')
            })
            .ok_or("插件只接受声明范围内的一项文本输入")?;
        let guard = archive::ToolGrant::open(
            &turn.dir,
            &turn.sid,
            field(ctx, "persona_id")?,
            ctx["persona_revision"].as_i64().ok_or("人格版本无效")?,
            grant["revision"].as_i64().ok_or("授权版本无效")?,
        )?;
        if !guard.current() || turn.pending() {
            return Err("会话或授权已变更".into());
        }
        let detail = format!(
            "插件包 SHA-256\n{}\n结果将返回当前模型。勾选联网后，插件可向对应域名发送数据，已发出的请求无法撤回。",
            self.digest
        );
        let info = json!({"id":self.id,"tool":self.tool,"sha256":self.digest,"input":input});
        let selected = turn
            .request(
                &format!("{} / {}", self.id, self.tool),
                &detail,
                info,
                self.permissions.clone(),
            )
            .await?
            .ok_or("插件调用未获批准，请勿重复请求")?;
        let req = json!({"op":"plugin_run","id":self.id,"tool":self.tool,"input":input,
            "expected_sha256":self.digest,"expected_revision":self.revision,"session_permissions":selected});
        let active = Arc::clone(turn);
        let dir = turn.dir.clone();
        // Keep the ticket until the worker has discarded or committed its KV.
        // Dropping a spawn_blocking handle cannot stop a native worker.
        let reply = tokio::task::spawn_blocking(move || {
            bo_plugin::run_guarded(&dir, &req, move || {
                active.check().is_ok() && !active.pending() && guard.current()
            })
        })
        .await
        .map_err(|_| "插件工作线程异常，勿重复执行")??;
        let result = reply["result"]
            .as_str()
            .map(|value| redact_settings(value.to_owned(), &self.settings))
            .unwrap_or_else(|| "[插件输出不可显示]".into());
        Ok(json!({"ok":true,"untrusted_plugin_output":result}))
    }
}
