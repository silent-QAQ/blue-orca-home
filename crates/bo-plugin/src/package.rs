use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_MANIFEST: usize = 16 * 1024;
const MAX_MODULE: usize = 256 * 1024;
pub type Settings = BTreeMap<String, String>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    api: u32,
    runtime: String,
    entry: String,
    #[serde(default)]
    description: String,
    min_host: Option<String>,
    platforms: Option<Vec<String>>,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub config: Option<Config>,
    pub tools: Vec<Tool>,
    #[serde(default)]
    pub tasks: Vec<BackgroundTask>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundTask {
    pub name: String,
    pub tool: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    description: String,
    #[serde(default = "ask")]
    danger: String,
    pub schema: Option<Value>,
    #[serde(default)]
    pub input_format: InputFormat,
    pub permissions: Option<Vec<String>>,
    pub agent: Option<bool>,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum InputFormat {
    #[default]
    Text,
    Json,
}
fn ask() -> String {
    "ask".into()
}

// Only bounded, non-secret string settings are supported in this ABI.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    r#type: String,
    properties: BTreeMap<String, Property>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Property {
    r#type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    default: String,
}

fn identifier(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

pub fn version(text: &str) -> Result<Version> {
    Version::parse(text).map_err(|_| Error("插件版本格式错误"))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_MANIFEST || text.contains('\0') {
            return Err(Error("插件清单长度或内容非法"));
        }
        let m: Self = toml::from_str(text).map_err(|_| Error("plugin.toml 格式或字段不支持"))?;
        if !identifier(&m.id)
            || m.id.len() < 2
            || m.name.trim().is_empty()
            || m.name.len() > 128
            || m.name.chars().any(char::is_control)
        {
            return Err(Error("插件 ID 或名称非法"));
        }
        version(&m.version)?;
        let host = version(env!("CARGO_PKG_VERSION"))?;
        if m.api != 1
            || m.min_host
                .as_deref()
                .map(version)
                .transpose()?
                .is_some_and(|min| min.cmp_precedence(&host).is_gt())
        {
            return Err(Error("插件 API 或最低宿主版本不兼容"));
        }
        if m.runtime != "wasm" || m.entry != "plugin.wasm" {
            return Err(Error("仅支持入口为 plugin.wasm 的 Core Wasm 包"));
        }
        let os = std::env::consts::OS;
        if !matches!(os, "android" | "windows" | "linux")
            || m.platforms.as_ref().is_some_and(|list| {
                !list.iter().any(|p| p == os)
                    || list
                        .iter()
                        .any(|p| !matches!(p.as_str(), "android" | "windows" | "linux"))
            })
        {
            return Err(Error("插件平台不兼容"));
        }
        let mut permissions = BTreeSet::new();
        if m.permissions.len() > 18
            || m.permissions.iter().any(|p| {
                let supported = matches!(p.as_str(), "kv" | "config")
                    || p.strip_prefix("net:https://")
                        .is_some_and(bo_capabilities::plugin_domain);
                !supported || !permissions.insert(p.as_str())
            })
        {
            return Err(Error(
                "权限重复、过多或无效，仅支持 kv、config 和 net:https://精确小写域名",
            ));
        }
        if let Some(config) = &m.config
            && (!permissions.contains("config")
                || config.r#type != "object"
                || config.properties.len() > 16
                || config.properties.iter().any(|(key, p)| {
                    !identifier(key)
                        || p.r#type != "string"
                        || p.default.len() > 512
                        || p.title.len() > 128
                }))
        {
            return Err(Error("仅支持声明 config 权限的文本设置"));
        }
        let mut tools = BTreeSet::new();
        if !(1..=16).contains(&m.tools.len())
            || m.tools.iter().any(|t| {
                !identifier(&t.name)
                    || !tools.insert(&t.name)
                    || !matches!(t.danger.as_str(), "ask" | "safe" | "full")
                    || t.schema.as_ref().is_some_and(|s| !s.is_object())
            })
        {
            return Err(Error("插件工具名、风险级别或描述格式错误"));
        }
        for tool in &m.tools {
            if tool.input_format == InputFormat::Json {
                crate::arguments::check_schema(
                    tool.schema
                        .as_ref()
                        .ok_or(Error("JSON 工具必须声明 schema"))?,
                )
                .map_err(Error)?;
            }
            if let Some(rights) = &tool.permissions {
                let mut seen = BTreeSet::new();
                if rights
                    .iter()
                    .any(|p| !permissions.contains(p.as_str()) || !seen.insert(p))
                {
                    return Err(Error("工具权限重复或未在插件中声明"));
                }
            }
        }
        let mut task_names = BTreeSet::new();
        if m.tasks.len() > 8
            || m.tasks.iter().any(|task| {
                !identifier(&task.name)
                    || !task_names.insert(&task.name)
                    || !m.tools.iter().any(|tool| tool.name == task.tool)
            })
        {
            return Err(Error("后台任务名称重复、数量超限或引用了未知工具"));
        }
        Ok(m)
    }

    pub fn settings(&self, saved: &Settings) -> Settings {
        self.config
            .iter()
            .flat_map(|c| &c.properties)
            .map(|(k, p)| (k.clone(), saved.get(k).unwrap_or(&p.default).clone()))
            .collect()
    }
}

pub struct Package {
    pub text: String,
    pub wasm: Vec<u8>,
    pub sha256: String,
}

impl Package {
    pub fn from_request(req: &Value) -> Result<Self> {
        match req["source"].as_str() {
            Some("local") => {}
            // Pin the manifest + module together, independently of the download.
            // verify() recomputes this digest on both preview and installation.
            Some("market") => {
                if req["sha256"]
                    != "142de6b992d1a499e6c371e07a6a1f328c24227554113193bf9fb1fff3963a24"
                {
                    return Err(Error("插件包与市场版本不符，请更新应用后重试"));
                }
            }
            _ => return Err(Error("不支持的插件包来源")),
        }
        let text = req["manifest"]
            .as_str()
            .filter(|s| s.len() <= MAX_MANIFEST)
            .ok_or(Error("缺少清单或清单过大"))?;
        let encoded = req["wasm_base64"]
            .as_str()
            .filter(|s| s.len() <= MAX_MODULE.div_ceil(3) * 4)
            .ok_or(Error("缺少模块或模块过大"))?;
        let wasm = STANDARD
            .decode(encoded)
            .map_err(|_| Error("WASM 编码错误"))?;
        if req["size"].as_u64() != Some((text.len() + 1 + wasm.len()) as u64) {
            return Err(Error("插件包长度校验失败"));
        }
        let sha256 = req["sha256"]
            .as_str()
            .filter(|s| s.len() == 64)
            .ok_or(Error("缺少有效 SHA-256"))?;
        Ok(Self {
            text: text.into(),
            wasm,
            sha256: sha256.into(),
        })
    }

    pub fn verify(&self) -> Result<Manifest> {
        let digest = Sha256::new()
            .chain_update(self.text.as_bytes())
            .chain_update([0])
            .chain_update(&self.wasm)
            .finalize();
        if self.wasm.len() > MAX_MODULE || format!("{digest:x}") != self.sha256 {
            return Err(Error("插件摘要校验失败"));
        }
        Manifest::parse(&self.text)
    }
}
