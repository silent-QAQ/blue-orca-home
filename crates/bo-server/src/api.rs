use crate::vault::{Failure, Vault};
use bo_storage::providers::{self, Provider, ProviderError, SecretUpdate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
#[path = "uploads.rs"]
mod uploads;
pub use uploads::Uploads;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Connections {
    List,
    Delete {
        id: String,
        revision: i64,
    },
    Save {
        id: String,
        revision: i64,
        name: String,
        base_url: String,
        enabled: bool,
        timeout_seconds: u16,
        key: String,
        clear: bool,
    },
}

fn provider_error(error: ProviderError) -> Failure {
    match error {
        ProviderError::Invalid => {
            "请检查连接名称、地址和超时时间，地址不能包含凭据、查询参数或片段"
        }
        ProviderError::KeyRequired => "地址或协议已变更，请重新输入或明确清除密钥",
        ProviderError::Conflict => "连接已变更，请刷新后再试",
        ProviderError::Storage(_) => "无法访问连接数据，请检查是否仍有模型使用该连接",
    }
}

impl Connections {
    pub fn run(self, dir: &Path, vault: &Vault) -> Result<Value, Failure> {
        let _access = bo_session::try_profile_access().ok_or("恢复期间无法操作连接")?;
        match self {
            Self::List => {
                let rows = providers::list(dir).map_err(provider_error)?;
                return Ok(Value::Array(rows.into_iter().map(|p| json!({
                    "id": p.id, "name": p.name, "base_url": p.base_url, "protocol": p.protocol,
                    "enabled": p.enabled, "timeout_seconds": p.timeout_seconds,
                    "revision": p.revision, "has_key": p.has_key
                })).collect()));
            }
            Self::Delete { id, revision } => providers::delete(dir, &id, revision),
            Self::Save {
                id,
                revision,
                name,
                base_url,
                enabled,
                timeout_seconds,
                key,
                clear,
            } => {
                let key = Zeroizing::new(key);
                let p = Provider {
                    id,
                    revision,
                    name,
                    base_url,
                    enabled,
                    timeout_seconds,
                    protocol: "openai-compatible".into(),
                    has_key: false,
                };
                let change = match (clear, key.is_empty()) {
                    (true, false) => return Err("请勿同时清除和替换密钥"),
                    (true, true) => SecretUpdate::Clear,
                    (false, true) => SecretUpdate::Keep,
                    (false, false) => {
                        if key.chars().any(|c| c.is_control() || c.is_whitespace()) {
                            return Err("密钥不能包含空白或控制字符");
                        }
                        let context =
                            format!("bo-provider-v1\0{}\0{}\0{}", p.id, p.protocol, p.base_url);
                        SecretUpdate::Replace(vault.seal(context.as_bytes(), key.as_bytes())?)
                    }
                };
                providers::save(dir, &p, change)
            }
        }
        .map_err(provider_error)?;
        Ok(json!({"ok":true}))
    }
}

// Do not forward arbitrary operation names, file paths or additional fields to the core.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Snapshot {},
    Diagnostics {},
    AiPreview {
        config: Value,
    },
    AiImport {
        config: Value,
        revision: i64,
        confirmed: bool,
    },
    RemoteModels {
        provider_id: String,
    },
    Probe {
        purpose: Option<String>,
        provider_id: String,
        name: String,
    },
    PutModel {
        provider_id: String,
        name: String,
    },
    ModelCompatibility {
        model_id: String,
        expected_revision: i64,
        reasoning_compatibility: Option<ReasoningOptions>,
    },
    Bind {
        purpose: Purpose,
        #[serde(skip_serializing_if = "Option::is_none")]
        model_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model_ids: Option<Vec<String>>,
    },
    ModelProfile {
        model_id: String,
        expected_revision: i64,
        profile: BTreeMap<String, Value>,
    },
    PutPersona {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        name: String,
        prompt: String,
    },
    Trash {
        session_id: String,
    },
    Restore {
        session_id: String,
    },
    Search {
        session_id: String,
        query: String,
        offset: u16,
        limit: u8,
    },
    Pin {
        session_id: String,
        seq: i64,
        pinned: bool,
    },
    Facts {
        session_id: String,
    },
    FactHistory {
        session_id: String,
        id: String,
    },
    PutFact {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        revision: i64,
        text: String,
        shared: bool,
    },
    DeleteFact {
        session_id: String,
        id: String,
        revision: i64,
    },
    GetPeople {},
    SavePeople {
        owner: BTreeMap<String, String>,
        share_owner: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        owner_chat_memory: Option<bool>,
        enabled: bool,
        qq_allowlist: Vec<String>,
        revision: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        qq_transient: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        qq_paused: Option<bool>,
    },
    DailyMemories {
        session_id: String,
    },
    Diaries {
        session_id: String,
    },
    DiaryRetry {
        session_id: String,
        confirmed: bool,
    },
    DiarySettings {
        auto_diary: bool,
        revision: i64,
        confirmed: bool,
    },
    MemorySettings {
        context_tokens: u32,
        facts_max_lines: u16,
        recall_tokens: u16,
        revision: i64,
    },
    UploadPart {
        upload: Option<String>,
        offset: usize,
        total: usize,
        data: String,
    },
    UploadCancel {
        upload: String,
    },
    MediaImport {
        upload: String,
        mime: String,
        session: String,
    },
    Stickers,
    AddSticker {
        media: String,
        label: String,
    },
    RemoveSticker {
        id: String,
    },
    MediaList {
        offset: u32,
    },
    MediaOpen {
        id: String,
    },
    MediaSearch {
        text: String,
        count: u8,
        confirmed: bool,
    },
    MediaRead {
        url: String,
        max_chars: u16,
        confirmed: bool,
    },
    RemoteVision {
        url: String,
        text: String,
        confirmed: bool,
    },
    MediaVision {
        id: String,
        text: String,
        confirmed: bool,
    },
    MediaImage {
        text: String,
        size: String,
        confirmed: bool,
    },
    MediaTts {
        text: String,
        voice: String,
        confirmed: bool,
    },
    PluginApi {},
    PluginList {},
    PluginInstallExample {
        confirmed: bool,
    },
    PluginImport {
        upload: String,
        manifest: String,
        size: u32,
        sha256: String,
        update: bool,
        confirmed: bool,
    },
    PluginGrant {
        id: String,
        expected_sha256: String,
        permission: String,
        confirmed: bool,
    },
    PluginRevoke {
        id: String,
        expected_sha256: String,
        permission: String,
    },
    PluginConfigure {
        id: String,
        expected_sha256: String,
        settings: BTreeMap<String, String>,
    },
    PluginEnable {
        id: String,
        expected_sha256: String,
        confirmed: bool,
    },
    PluginDisable {
        id: String,
        expected_sha256: String,
    },
    PluginReload {
        id: String,
        expected_sha256: String,
        confirmed: bool,
    },
    PluginRemove {
        id: String,
        expected_sha256: String,
        confirmed: bool,
    },
    PluginRun {
        id: String,
        expected_sha256: String,
        expected_revision: i64,
        tool: String,
        input: String,
        approved: Vec<String>,
        confirmed: bool,
    },
    PutSession {
        #[serde(skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        title: String,
        persona_id: String,
        isolated: bool,
    },
    CommunityDrafts {
        session_id: String,
    },
    CommunityPublishOptions,
    PublishCommunityDraft {
        session_id: String,
        id: String,
        version: i64,
        numbers_reviewed_version: Option<i64>,
        account: String,
    },
    ChangeCommunityDraft {
        session_id: String,
        id: String,
        version: i64,
        action: String,
        draft: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        numbers_reviewed_version: Option<i64>,
    },
    Plans {
        session_id: String,
    },
    AddPlan {
        session_id: String,
        task: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        minutes: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delay: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        first_at: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        daily: Option<DailyPlan>,
    },
    ChangePlan {
        session_id: String,
        id: String,
        action: String,
    },
    ClearNotes {
        session_id: String,
    },
    StudySharing {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
    },
    History {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
        limit: u8,
    },
    ToolHistory {
        session_id: String,
    },
    GetSettings {},
    RuntimeMode {
        runtime_mode: String,
    },
    InteractionStart {
        port: u16,
        token: String,
    },
    InteractionStop {},
    InteractionReverseStart {
        url: String,
        token: String,
    },
    InteractionStatus {},
    InteractionTunnel {
        host: String,
        user: String,
        ssh_port: u16,
        relay_port: u16,
    },
    SaveSettings {
        permission: Permission,
    },
    Append {
        turn_id: String,
        text: String,
    },
    Approvals {},
    Decide {
        id: String,
        allow: bool,
        #[serde(default)]
        approved: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyPlan {
    time: String,
    zone: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Chat,
    Diary,
    Vision,
    Image,
    Tts,
    Stt,
    Embedding,
    Rerank,
    Search,
    Custom,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningOptions {
    response_field: String,
    request_field: String,
    fill_missing: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Off,
    Ask,
    Full,
}

fn media_token(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn valid_resource(id: &str, audio: bool) -> bool {
    let Some((folder, file)) = id.rsplit_once('/') else {
        return false;
    };
    let Some((name, ext)) = file.rsplit_once('.') else {
        return false;
    };
    if !media_token(name) {
        return false;
    }
    if folder == "media/tts/voice" {
        return audio && matches!(ext, "wav" | "mp3" | "ogg");
    }
    (folder == "media/imagegen/images"
        || folder
            .strip_prefix("media/uploads/")
            .is_some_and(media_token))
        && matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif")
}

pub(super) fn valid_media_id(id: &str) -> bool {
    valid_resource(id, false)
}

impl Command {
    pub fn allowed_on(&self, local_publish: bool) -> bool {
        local_publish
            || !matches!(
                self,
                Self::PublishCommunityDraft { .. }
                    | Self::RuntimeMode { .. }
                    | Self::InteractionStart { .. }
                    | Self::InteractionReverseStart { .. }
                    | Self::InteractionStop { .. }
                    | Self::InteractionStatus { .. }
                    | Self::InteractionTunnel { .. }
            )
    }

    pub fn run(
        self,
        dir: &Path,
        vault: &Vault,
        uploads: &Uploads,
        local_publish: bool,
    ) -> Result<Value, Failure> {
        let execute =
            |req| bo_session::execute(dir, req, vault, &|_, _| {}).map_err(|e| safe_error(&e));
        let mut request = match self {
            Self::CommunityPublishOptions => return Ok(crate::publish::options(local_publish)),
            Self::PublishCommunityDraft {
                session_id,
                id,
                version,
                numbers_reviewed_version,
                account,
            } => {
                if !local_publish {
                    return Err("请在本机控制台发布");
                }
                return crate::publish::run(
                    dir,
                    &session_id,
                    &id,
                    version,
                    numbers_reviewed_version,
                    &account,
                );
            }
            Self::History {
                limit: 0 | 51.., ..
            }
            | Self::Search {
                limit: 0 | 51.., ..
            } => {
                return Err("每次可读取 1 至 50 条消息");
            }
            Self::UploadPart {
                upload,
                offset,
                total,
                data,
            } => {
                return uploads.part(upload, offset, total, &data);
            }
            Self::UploadCancel { upload } => {
                uploads.take(&upload, true)?;
                return Ok(json!({"ok":true}));
            }
            Self::MediaImport {
                upload,
                session,
                mime,
            } => {
                if !media_token(&session)
                    || !matches!(
                        mime.as_str(),
                        "" | "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                    )
                {
                    return Err("请选择 PNG、JPEG、WebP 或 GIF 图片");
                }
                let mut req = json!({"op":"media_import", "session":session, "mime":mime});
                req["data"] = Value::String(uploads.take(&upload, false)?);
                req
            }
            Self::PluginImport {
                upload,
                manifest,
                size,
                sha256,
                update,
                confirmed,
            } => {
                if !confirmed
                    || manifest.len() > 16384
                    || size > 278529
                    || sha256.len() != 64
                    || !sha256.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err("请确认插件清单、包大小和校验值");
                }
                let op = if update {
                    "plugin_update"
                } else {
                    "plugin_install"
                };
                let mut req = json!({"op":op,"source":"local","manifest":manifest,"size":size,"sha256":sha256});
                req["wasm_base64"] = Value::String(uploads.take(&upload, false)?);
                req
            }
            other => serde_json::to_value(other).map_err(|_| "参数无效")?,
        };
        if request["confirmed"] == false {
            return Err("请先明确确认操作");
        }
        if let Some(fields) = request.as_object_mut() {
            fields.remove("confirmed");
        }
        match request["op"].as_str() {
            Some("remote_vision") => {
                if !request["url"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("https://") && s.len() <= 8192)
                {
                    return Err("请填写公网 HTTPS 图片地址");
                }
                request["op"] = json!("media_vision");
                request["purpose"] = json!("vision");
                request["allow_remote"] = json!(true);
            }
            Some("media_open") => {
                if !request["id"]
                    .as_str()
                    .is_some_and(|id| valid_resource(id, true))
                {
                    return Err("媒体引用无效");
                }
                request["data"] = json!(true);
            }
            Some("media_vision") => {
                if !request["id"].as_str().is_some_and(valid_media_id) {
                    return Err("图片引用无效");
                }
                request["purpose"] = json!("vision");
            }
            Some("media_tts") => request["purpose"] = json!("tts"),
            Some("media_image") => request["purpose"] = json!("image"),
            Some("diary_settings" | "memory_settings" | "runtime_mode") => {
                request["op"] = json!("save_settings")
            }
            Some("plugin_run") => {
                // Only the rights reviewed for this execution and still granted can reach the guest.
                let list = execute(json!({"op":"plugin_list"}))?;
                let plugin = list["plugins"]
                    .as_array()
                    .and_then(|plugins| {
                        plugins.iter().find(|p| {
                            p["id"] == request["id"] && p["sha256"] == request["expected_sha256"]
                        })
                    })
                    .ok_or("插件版本已变化，请刷新")?;
                let approved = request["approved"].as_array().ok_or("权限选择无效")?;
                let granted = plugin["granted"].as_array().ok_or("插件授权无效")?;
                if plugin["revision"] != request["expected_revision"]
                    || approved.len() > granted.len()
                    || approved
                        .iter()
                        .enumerate()
                        .any(|(i, p)| !granted.contains(p) || approved[..i].contains(p))
                {
                    return Err("插件授权已变化，请刷新并重新确认");
                }
                request["session_permissions"] = request["approved"].clone();
                if let Some(fields) = request.as_object_mut() {
                    fields.remove("approved");
                }
            }
            _ => {}
        }
        let settings = matches!(
            request["op"].as_str(),
            Some("get_settings" | "save_settings")
        );
        let data = execute(request)?;
        if settings {
            Ok(
                json!({"permission":data["permission"],"auto_diary":data["auto_diary"],"revision":data["revision"],
                "context_tokens":data["context_tokens"],"facts_max_lines":data["facts_max_lines"],"recall_tokens":data["recall_tokens"],"runtime_mode":data["runtime_mode"]}),
            )
        } else {
            Ok(data)
        }
    }
}

pub fn safe_error(error: &str) -> Failure {
    if error == "请填写 SSH 用户名和服务器域名或 IPv4 地址" {
        return "请填写 SSH 用户名和服务器域名或 IPv4 地址";
    }
    if error == "请检查 SSH 端口和中转端口" {
        return "请检查 SSH 端口和中转端口";
    }
    // Never echo upstream messages, request fields or database errors.
    let message = error.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if has(&["onebot", "运行模式", "切换模式"]) {
        "OneBot 或运行模式操作未完成，请检查网关、连接和当前任务"
    } else if has(&["ai 配置"]) {
        "AI 配置无效或已变化，请检查地址、模型列表并重新导入"
    } else if has(&["取消", "停止", "cancel"]) {
        "已停止生成"
    } else if has(&["超时", "timeout", "timed out"]) {
        "连接超时，请检查网络和超时设置"
    } else if has(&[
        "密钥",
        "认证",
        "鉴权",
        "凭据",
        "unauthorized",
        "401",
        "403",
        "auth",
    ]) {
        "认证失败，请检查连接密钥和权限"
    } else if has(&["限流", "429"]) {
        "请求过于频繁，请稍后再试"
    } else if has(&["队列", "繁忙", "busy"]) {
        "会话繁忙，请稍后再试"
    } else if has(&["主人资料", "qq 名单"]) {
        "请检查 QQ、B 站 UID 和生日（YYYY-MM-DD），QQ 名单最多 256 人"
    } else if has(&["上下文", "context"]) {
        "上下文容量不足，请缩短输入或新建会话"
    } else if has(&["思考", "reasoning"]) {
        "模型思考协议不兼容，请检查模型配置"
    } else if has(&["100 个字符"]) {
        "当前会话的独立事实合计不能超过 100 个字符"
    } else if has(&["完整历史"]) {
        "暂无可整理的历史，最近一轮始终保留"
    } else if has(&["已变更", "已更改", "已被修改"]) {
        "数据已变化，请刷新后重试"
    } else if has(&["插件", "wasm", "sha-256", "更高版本"]) {
        "插件操作失败，请检查包版本、校验值、权限和插件状态"
    } else if has(&["网页", "搜索", "公网", "域名", "链接"]) {
        "无法获取网页或搜索结果，请检查公网地址、网络和页面格式"
    } else if has(&["图片", "媒体", "音频"]) {
        "媒体不可用，请检查文件格式、大小和引用是否有效"
    } else if has(&["模型", "model"]) {
        "请检查模型名称、启用状态及聊天绑定"
    } else {
        "操作未完成，请检查连接、网络或会话状态"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn community_dispatch_requires_local_console_and_rejects_credentials() {
        let mut payload = json!({"op":"publish_community_draft","session_id":"agent:test",
            "id":"draft","version":3,"numbers_reviewed_version":3,"account":"123"});
        let command = serde_json::from_value::<Command>(payload.clone()).unwrap();
        assert!(!command.allowed_on(false));
        assert!(command.allowed_on(true));
        assert_eq!(serde_json::to_value(command).unwrap(), payload);
        payload["cookie"] = json!("fixture");
        assert!(serde_json::from_value::<Command>(payload).is_err());
        assert_eq!(crate::publish::options(false), json!({}));
    }

    #[test]
    fn agent_commands_preserve_fields_required_by_storage() {
        for request in [
            json!({"op":"study_sharing","session_id":"agent:test"}),
            json!({"op":"study_sharing","session_id":"agent:test","enabled":false}),
            json!({"op":"add_plan","session_id":"agent:test","task":"学习","minutes":60,"first_at":1800000000}),
            json!({"op":"add_plan","session_id":"agent:test","task":"学习","daily":{"time":"09:00","zone":"Asia/Shanghai"}}),
            json!({"op":"change_community_draft","session_id":"agent:test","id":"draft","version":2,
                "action":"handoff","draft":null,"numbers_reviewed_version":2}),
        ] {
            let command = serde_json::from_value::<Command>(request.clone()).unwrap();
            assert_eq!(serde_json::to_value(command).unwrap(), request);
        }
        assert!(
            serde_json::from_value::<Command>(json!({"op":"add_plan","session_id":"agent:test",
            "task":"学习","daily":{"time":"09:00","zone":"Asia/Shanghai","path":"extra"}}))
            .is_err()
        );
    }

    #[test]
    fn only_desktop_operations_are_accepted() {
        for payload in [
            json!({"op":"send"}),
            json!({"op":"export"}),
            json!({"op":"account_status"}),
            json!({"op":"account_login","username":"fixture","password":"fixture"}),
            json!({"op":"bind","purpose":"chat","model_id":"m","path":"x"}),
            json!({"op":"bind","purpose":"unknown","model_id":"m"}),
        ] {
            assert!(serde_json::from_value::<Command>(payload).is_err());
        }
        let valid = json!({"op":"history","session_id":"s","limit":20});
        let cmd = serde_json::from_value::<Command>(valid.clone()).unwrap();
        assert_eq!(serde_json::to_value(cmd).unwrap(), valid);
        assert_ne!(safe_error("401 token=test"), safe_error("timeout"));
        assert!(!safe_error("401 token=test").contains("test"));
    }
}
