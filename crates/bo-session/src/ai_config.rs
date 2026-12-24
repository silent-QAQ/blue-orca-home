//! Parse a portable configuration without contacting its endpoint or returning secrets.
use super::{Platform, Reply, field};
use bo_llm::Endpoint;
use bo_storage::providers::{self, Provider, SecretUpdate};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};

const INVALID: &str = "AI 配置无效，请检查版本、地址与模型列表";

pub(super) fn command(dir: &Path, req: &Value, key: &dyn Platform) -> Reply {
    let cfg = &req["config"];
    if cfg["format"] != "blue-orca-ai"
        || cfg["version"] != 1
        || cfg["protocol"] != "openai-compatible"
    {
        return Err(INVALID.into());
    }
    let name = field(cfg, "name")?.trim();
    let base = field(cfg, "base_url")?.trim().trim_end_matches('/');
    let secret = cfg["api_key"].as_str().ok_or(INVALID)?;
    if name.chars().count() > 80
        || name.chars().any(char::is_control)
        || secret.is_empty()
        || secret.len() > 4096
        || secret.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(INVALID.into());
    }
    let ep = Endpoint {
        base_url: base.into(),
        key: vec![],
        timeout_seconds: 120,
    };
    let mut url = ep.models_url().map_err(|_| INVALID)?;
    let path = url
        .path()
        .strip_suffix("/models")
        .ok_or(INVALID)?
        .to_owned();
    url.set_path(&path);
    let base = url.as_str().trim_end_matches('/');
    let models = cfg["models"]
        .as_array()
        .filter(|rows| (1..=1024).contains(&rows.len()))
        .ok_or(INVALID)?;
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for row in models {
        let s = row.as_str().ok_or(INVALID)?.trim();
        if s.is_empty() || s.chars().count() > 256 || s.chars().any(char::is_control) {
            return Err(INVALID.into());
        }
        if seen.insert(s) {
            names.push(s)
        }
    }
    let mut tts = vec![];
    if let Some(values) = cfg.get("tts") {
        for val in values.as_array().ok_or(INVALID)? {
            let item = val.as_str().filter(|x| seen.contains(x)).ok_or(INVALID)?;
            if !tts.contains(&item) {
                tts.push(item);
            }
        }
    }
    let id = format!("ai-{:x}", Sha256::digest(base.as_bytes()))[..35].to_owned();
    let old = providers::list(dir)
        .map_err(|_| "无法读取连接")?
        .into_iter()
        .find(|p| p.id == id || (p.id == "workbuddy" && p.base_url.trim_end_matches('/') == base));
    if old.as_ref().is_some_and(|p| {
        p.base_url.trim_end_matches('/') != base || p.protocol != "openai-compatible"
    }) {
        return Err("AI 配置对应的地址已被手动修改，请检查原连接".into());
    }
    let revision = old.as_ref().map_or(0, |p| p.revision);
    if req["op"] == "ai_preview" {
        return Ok(
            json!({"name":name,"base_url":base,"models":names,"tts":tts,"revision":revision}),
        );
    }
    if req["revision"].as_i64() != Some(revision) {
        return Err("AI 配置已变化，请重新导入".into());
    }
    let provider = old.unwrap_or(Provider {
        id,
        name: name.into(),
        base_url: base.into(),
        protocol: "openai-compatible".into(),
        enabled: true,
        timeout_seconds: 120,
        revision,
        has_key: false,
    });
    if !provider.enabled {
        return Err("请先启用该连接再导入 AI 配置".into());
    }
    let context = format!(
        "bo-provider-v1\0{}\0{}\0{}",
        provider.id, provider.protocol, provider.base_url
    );
    let sealed = key
        .seal(context.into_bytes(), secret.as_bytes().to_vec())
        .ok_or("无法加密连接密钥")?;
    let added = providers::save_with_models(dir, &provider, SecretUpdate::Replace(sealed), &names)
        .map_err(|_| "AI 配置保存失败，请重新导入")?;
    Ok(json!({"id":provider.id,"added":added}))
}
