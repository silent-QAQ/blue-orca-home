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
    input: bo_plugin::ToolInput,
}

impl Registry {
    pub fn load(dir: &Path, grant: &Value, defs: &mut Value, room: usize) -> Self {
        if !matches!(grant["permission"].as_str(), Some("ask" | "full")) {
            return Self::default();
        }
        let Ok(catalog) = bo_plugin::command(dir, &json!({"op":"plugin_list"})) else {
            return Self::default();
        };
        Self::from_catalog(&catalog, grant, defs, room)
    }

    fn from_catalog(catalog: &Value, grant: &Value, defs: &mut Value, mut room: usize) -> Self {
        let mut out = Self::default();
        let Some(items) = defs.as_array_mut() else {
            return out;
        };
        for plugin in catalog["plugins"].as_array().into_iter().flatten() {
            if plugin["status"] != "enabled" {
                continue;
            }
            let (Some(id), Some(digest), Some(revision)) = (
                plugin["id"].as_str(),
                plugin["sha256"].as_str(),
                plugin["revision"].as_i64(),
            ) else {
                continue;
            };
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
                if spec["agent"] == false
                    || (spec["danger"] == "full" && grant["permission"] != "full")
                {
                    continue;
                }
                let Some(tool) = spec["name"].as_str() else {
                    continue;
                };
                let Some(input) = bo_plugin::ToolInput::from_spec(spec) else {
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
                    "parameters":input.parameters()}});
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
                        permissions: spec["granted"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                        settings: settings.clone(),
                        input,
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
        let input = self.input.encode(args)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_receives_only_eligible_tools_and_their_own_rights() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        bo_plugin::command(dir, &json!({"op":"plugin_install_example"})).unwrap();
        let mut defs = json!([]);
        let grant = json!({"permission":"ask"});
        let registry = Registry::load(dir, &grant, &mut defs, 8192);
        let legacy = registry
            .get(defs[0]["function"]["name"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            legacy.input.encode(&json!({"input":"文本"})).unwrap(),
            "文本"
        );
        assert!(legacy.input.encode(&json!({"input":"文本","x":1})).is_err());
        let catalog = json!({"plugins":[{
            "status":"enabled","id":"demo.task","revision":1,"sha256":"test",
            "tools":[
                {"name":"save","granted":["kv"],"input_format":"json",
                 "schema":{"type":"object","properties":{"title":{"type":"string"}},"required":["title"]}},
                {"name":"last","agent":false},{"name":"admin","danger":"full"},
                {"name":"legacy","schema":{"type":"object","properties":{}}}
            ]
        }]});
        let mut defs = json!([]);
        let registry = Registry::from_catalog(&catalog, &grant, &mut defs, 8192);
        assert_eq!(defs.as_array().unwrap().len(), 1);
        let function = &defs[0]["function"];
        assert_eq!(
            function["parameters"]["properties"]["title"]["type"],
            "string"
        );
        let entry = registry.get(function["name"].as_str().unwrap()).unwrap();
        assert_eq!(entry.permissions, ["kv"]);
        assert!(entry.input.encode(&json!({})).is_err());
    }
}
