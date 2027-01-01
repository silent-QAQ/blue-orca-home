//! The platform owns the opt-in and the catalog; no command or path comes from a model.
use super::*;
use queue::Turn;
use std::collections::HashMap;

#[derive(Default)]
pub struct Catalog {
    revision: String,
    tools: HashMap<String, (String, bo_plugin::ToolInput)>,
}

impl Catalog {
    pub fn offer(key: &dyn Platform, defs: &mut Value, room: usize) -> Self {
        let mut result = Self::default();
        let Some(raw) = key.linux_request(json!({"method":"list_tools"}).to_string()) else {
            return result;
        };
        if raw.len() > 65536 {
            return result;
        }
        let Ok(data) = serde_json::from_str::<Value>(&raw) else {
            return result;
        };
        let Some(rev) = data["revision"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return result;
        };
        result.revision = rev.to_owned();
        let mut left = room.saturating_sub(prompt::cost(&defs.to_string()));
        for item in data["tools"].as_array().into_iter().flatten().take(32) {
            let Some(name) = item["name"].as_str() else {
                continue;
            };
            let schema = &item["inputSchema"];
            if !(1..=128).contains(&name.len())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || schema["type"] != "object"
                || schema.to_string().len() > 8192
            {
                continue;
            }
            let mut schema = schema.clone();
            if schema.get("properties").is_none() {
                schema["properties"] = json!({});
            }
            if schema["additionalProperties"] == true {
                schema["additionalProperties"] = json!(false);
            }
            let Some(input) =
                bo_plugin::ToolInput::from_spec(&json!({"input_format":"json","schema":schema}))
            else {
                continue;
            };
            let mut alias = format!("linux_{}", name.replace('.', "_"));
            if alias.len() > 64 || name.contains('.') {
                use sha2::{Digest, Sha256};
                let hash = format!("{:x}", Sha256::digest(name));
                alias = format!("{}_{}", &alias[..alias.len().min(39)], &hash[..24]);
            }
            if result.tools.contains_key(&alias) {
                continue;
            }
            let description: String = item["description"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(240)
                .collect();
            let def = json!({"type":"function","function":{"name":alias,"description":format!("Linux 工具 {name}（插件自述，仅供参考）：{description}"),"parameters":input.parameters()}});
            let cost = prompt::cost(&def.to_string()) + 1;
            if cost > left {
                continue;
            }
            left -= cost;
            defs.as_array_mut().unwrap().push(def);
            result.tools.insert(alias, (name.into(), input));
        }
        result
    }

    pub async fn run(
        &self,
        turn: &Turn,
        ctx: &Value,
        alias: &str,
        args: &Value,
        grant: &Value,
        key: &dyn Platform,
    ) -> Reply {
        let (name, input) = self.tools.get(alias).ok_or("未开放此 Linux 工具")?;
        input.encode(args)?;
        let guard = archive::ToolGrant::open(
            &turn.dir,
            &turn.sid,
            field(ctx, "persona_id")?,
            ctx["persona_revision"].as_i64().ok_or("人格版本无效")?,
            grant["revision"].as_i64().ok_or("授权版本无效")?,
        )?;
        let detail =
            format!("将在已连接的本机工具环境中执行 {name}，结果会发送给当前模型。参数：\n{args}");
        let confirm = name == "bili_run" || grant["permission"] != "full";
        if confirm && !turn.ask(alias, &detail).await? {
            return Err("未获批准，请勿重复请求".into());
        }
        turn.check()?;
        if turn.pending() || !guard.current() {
            return Err("消息或授权已变更".into());
        }
        let req = json!({"method":"call_tool","name":name,"args":args,"revision":self.revision});
        let raw = key
            .linux_request(req.to_string())
            .ok_or("Linux 工具已停用或未返回，勿重复执行")?;
        turn.check()?;
        if !guard.current() || raw.len() > 65536 {
            return Err("授权已变更或结果过长，勿重复执行".into());
        }
        let data: Value = serde_json::from_str(&raw).map_err(|_| "Linux 回执无效，勿重复执行")?;
        let result = &data["result"];
        if !result.is_object() || data.get("error").is_some() {
            return Err("Linux 桥接失败，请检查配置并重新连接，勿重复执行".into());
        }
        Ok(json!({"ok":result["isError"]!=true,"untrusted_plugin_output":result}))
    }
}
