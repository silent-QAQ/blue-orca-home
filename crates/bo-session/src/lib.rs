//! Shared command boundary. The platform invokes this on an IO worker.
#![forbid(unsafe_code)]
use bo_llm::Endpoint;
use bo_storage::{archive, chat, providers};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, RwLock},
};
mod ai_config;
pub mod bilibili;
mod channels;
mod conversation;
mod linux_tools;
mod onebot;
mod plugin_tools;
mod prompt;
#[cfg(any(windows, target_os = "linux"))]
pub mod publisher;
mod queue;
pub mod qzone;
#[cfg(any(windows, target_os = "linux"))]
pub mod sidecar;
mod tools;
mod transfer;
pub use channels::channel;
pub use onebot::shutdown as stop_interaction_gateway;
pub use queue::stop;
type Reply = Result<Value, String>;
type Delta<'a> = dyn Fn(&str, &str) + Send + Sync + 'a;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub use bo_capabilities::browser::WebView;
pub trait Platform: Send + Sync {
    /// Only an interactive, opted-in host can supply a Linux tool catalog.
    fn linux_request(&self, _request: String) -> Option<String> {
        None
    }
    /// Report a registered scheduled turn before model or tool work begins.
    fn plan_started(&self, _turn_id: &str) -> bool {
        true
    }
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    fn webview(&self) -> Option<&dyn WebView> {
        None
    }
    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>>;
    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>>;
}
fn field<'a>(req: &'a Value, k: &str) -> Result<&'a str, String> {
    req[k]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .ok_or_else(|| format!("请检查字段 {k}"))
}
fn connect(dir: &Path, id: &str, key: &dyn Platform) -> Result<Endpoint, String> {
    let p = providers::list(dir)
        .map_err(|_| "读取连接失败")?
        .into_iter()
        .find(|p| p.id == id && p.enabled)
        .ok_or("连接已停用或不存在")?;
    if !matches!(p.protocol.as_str(), "openai-compatible" | "openai") {
        return Err("当前仅支持 OpenAI 兼容协议".into());
    }
    let cipher =
        providers::sealed_key(dir, &p.id, p.revision).map_err(|_| "连接已变更，请重新选择")?;
    let secret = if let Some(bytes) = cipher {
        let aad = format!("bo-provider-v1\0{}\0{}\0{}", p.id, p.protocol, p.base_url);
        key.decrypt(aad.into_bytes(), bytes)
            .filter(|b| !b.is_empty())
            .ok_or("密钥无法解密，请重新填写")?
    } else {
        Vec::new()
    };
    Ok(Endpoint {
        base_url: p.base_url,
        key: secret,
        timeout_seconds: p.timeout_seconds,
    })
}
fn catalog_error(ep: &Endpoint, error: bo_llm::Error) -> String {
    use bo_llm::Error;
    let local = ep.models_url().is_ok_and(|url| {
        url.origin().ascii_serialization() == "http://127.0.0.1:7863"
            && matches!(
                url.path(),
                "/models" | "/v1/models" | "/v1/models/models" | "/v1/chat/completions/models"
            )
    });
    if !local {
        return error.to_string();
    }
    match error {
        Error::Auth if ep.key.is_empty() => {
            "反代缺少调用密钥（401）。请从同机反代导出 WorkBuddy-AI.json，在模型库快捷导入。"
        }
        Error::Auth => {
            "反代认证失败（401）。请重新导出并导入 WorkBuddy-AI.json，确认选择了导入的连接。"
        }
        Error::Forbidden => "反代拒绝读取模型（403）。请检查 WorkBuddy 授权和反代调用权限。",
        Error::Network => "无法连接本机反代。请在这台手机上启动反代并保持后台运行。",
        Error::Timeout => "反代读取模型超时。请在反代中查看可用模型，确认授权和网络正常。",
        Error::Http(404) => "反代模型地址不存在（404）。服务地址请填 http://127.0.0.1:7863/v1。",
        _ => return error.to_string(),
    }
    .into()
}
fn model(
    dir: &Path,
    purpose: &str,
    explicit: Option<&str>,
    key: &dyn Platform,
) -> Result<(Endpoint, String), String> {
    let (ep, name, _, _) = configured_model(dir, purpose, explicit, key)?;
    Ok((ep, name))
}
// Pin the destination shown before microphone/screen capture. Never send a
// recording to a lone chat model just because no STT binding was specified.
fn capture_target(dir: &Path, purpose: &str) -> Reply {
    if !matches!(purpose, "stt" | "vision") {
        return Err("不支持该采集用途".into());
    }
    let mut providers = providers::list(dir)
        .map_err(|_| "读取连接失败")?
        .into_iter()
        .filter(|p| p.enabled);
    let snapshot = chat::command(dir, &json!({"op":"snapshot"}))?;
    let (provider, name) = if purpose == "stt" && snapshot["configured"]["stt"] != true {
        let provider = providers.next().ok_or("请先在模型库添加转写 API 连接")?;
        if providers.next().is_some() {
            return Err("有多个连接，请在模型中心绑定语音转文字模型".into());
        }
        (provider, "gpt-4o-transcribe".to_owned())
    } else {
        let selected = model_route(dir, purpose, None)?
            .into_iter()
            .next()
            .ok_or("请先绑定可用模型")?;
        let provider = providers
            .find(|p| p.id == selected["provider_id"])
            .ok_or("连接已停用")?;
        (provider, field(&selected, "name")?.to_owned())
    };
    Ok(json!({"id":provider.id,"provider":provider.name,"model":name,"url":provider.base_url}))
}
fn configured_model(
    dir: &Path,
    purpose: &str,
    explicit: Option<&str>,
    key: &dyn Platform,
) -> Result<(Endpoint, String, Value, Value), String> {
    next_model(
        dir,
        &mut model_route(dir, purpose, explicit)?.into_iter(),
        key,
    )
}
fn connect_model(
    dir: &Path,
    m: Value,
    key: &dyn Platform,
) -> Result<(Endpoint, String, Value, Value), String> {
    Ok((
        connect(dir, field(&m, "provider_id")?, key)?,
        field(&m, "name")?.to_owned(),
        m["reasoning_compatibility"].clone(),
        m["profile"].clone(),
    ))
}
// Read metadata separately: a diary that has not reached its threshold needs no key.
fn model_route(dir: &Path, purpose: &str, explicit: Option<&str>) -> Result<Vec<Value>, String> {
    let snap = chat::command(dir, &json!({"op":"snapshot"}))?;
    let models = snap["models"].as_array().ok_or("模型列表无效")?;
    let ids = if let Some(id) = explicit {
        vec![json!(id)]
    } else if let Some(ids) = snap["routes"][purpose].as_array() {
        ids.clone()
    } else if models.len() == 1 && snap["configured"][purpose] != true {
        return Ok(models.clone());
    } else {
        return Err(format!("请先设置 {purpose} 用途的可用模型"));
    };
    let route: Vec<_> = ids
        .iter()
        .filter_map(|id| models.iter().find(|m| m["id"] == *id).cloned())
        .collect();
    if route.is_empty() {
        return Err("模型不可用，请检查连接".into());
    }
    Ok(route)
}
fn next_model(
    dir: &Path,
    route: &mut std::vec::IntoIter<Value>,
    key: &dyn Platform,
) -> Result<(Endpoint, String, Value, Value), String> {
    let mut last = String::from("没有可用模型");
    for model in route {
        match connect_model(dir, model, key) {
            Ok(model) => return Ok(model),
            Err(err) => last = err,
        }
    }
    Err(last)
}
fn run<T>(future: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(2)
        .build()
        .map_err(|_| "无法启动运行时")?;
    rt.block_on(future)
}
// Never block a decision or cancellation behind a pending restore.
static ACCESS: RwLock<()> = RwLock::new(());
/// Platform-specific provider operations share the restore exclusion boundary.
pub fn try_profile_access() -> Option<std::sync::RwLockReadGuard<'static, ()>> {
    ACCESS.try_read().ok()
}
/// Each application process owns one active data directory. Work is bounded per
/// transaction so that restoring data and live conversations can interleave.
pub fn start_memory_worker(dir: &Path) {
    start_plugin_worker(dir);
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let dir = dir.to_owned();
        let _ = std::thread::Builder::new()
            .name("orca-memory".into())
            .spawn(move || {
                loop {
                    let pending = try_profile_access().is_some_and(|_guard| {
                        chat::command(&dir, &json!({"op":"memory_tick"}))
                            .is_ok_and(|v| v["pending"] == true)
                    });
                    std::thread::sleep(if pending {
                        std::time::Duration::from_millis(100)
                    } else {
                        std::time::Duration::from_secs(300)
                    });
                }
            });
    });
}

/// Run durable plugin tasks while the host process is alive. Platform schedulers
/// may call this on process start; OS-level wakeups are deliberately separate.
pub fn start_plugin_worker(dir: &Path) {
    static STARTED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
    > = std::sync::OnceLock::new();
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    let started = STARTED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let Ok(mut started) = started.lock() else {
        return;
    };
    if !started.insert(dir.clone()) {
        return;
    }
    drop(started);
    let _ = std::thread::Builder::new()
        .name("orca-plugin-tasks".into())
        .spawn(move || {
            loop {
                let active = try_profile_access().is_some_and(|_guard| {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .min(i64::MAX as u128) as i64;
                    let Ok(_mode) = onebot::MODE.try_read() else {
                        return false;
                    };
                    if onebot::interaction(&dir) != Ok(false) {
                        return false;
                    }
                    let Ok(leases) = bo_plugin::claim_due_tasks(&dir, now, 30_000, 4) else {
                        return false;
                    };
                    let had_work = !leases.is_empty();
                    for lease in leases {
                        let _ = bo_plugin::run_task(&dir, &lease);
                    }
                    had_work
                });
                std::thread::sleep(if active {
                    std::time::Duration::from_secs(2)
                } else {
                    std::time::Duration::from_secs(10)
                });
            }
        });
}

/// Claim and execute at most one user plan. The caller owns the authenticated
/// platform key and decides whether the host is currently allowed to run work.
pub fn run_due_plan(dir: &Path, key: &dyn Platform) -> Result<bool, String> {
    let _mode = onebot::MODE.try_read().map_err(|_| "运行模式正在切换")?;
    if onebot::interaction(dir)? {
        return Ok(false);
    }
    let Some(plan) = chat::command(dir, &json!({"op":"claim_plan"}))?
        .as_object()
        .cloned()
    else {
        return Ok(false);
    };
    let sid = plan["session_id"].as_str().ok_or("计划会话无效")?;
    let turn = plan["turn_id"].as_str().ok_or("计划轮次无效")?;
    let result = run(conversation::send(
        dir,
        &json!({
            "session_id":sid,
            "turn_id":turn,
            "text":plan["text"],
            "scheduled":true,
            "offset_seconds":0
        }),
        key,
        &|_, _| {},
        false,
    ));
    let status = match &result {
        Ok(_) => "完成",
        Err(error) => error.as_str(),
    };
    let _ = chat::command(
        dir,
        &json!({"op":"finish_plan","turn_id":turn,"status":status}),
    );
    result.map(|_| true)
}
pub fn execute(dir: &Path, req: Value, key: &dyn Platform, delta: &Delta<'_>) -> Reply {
    use bo_storage::diagnostics::{self, Event};
    let event = match req["op"].as_str() {
        Some("send" | "avatar_design") => Some(Event::Chat),
        Some("probe" | "remote_models") => Some(Event::Model),
        Some("save_settings") => Some(Event::Settings),
        Some("channel_stop" | "channel_retry") => Some(Event::Channel),
        _ => None,
    };
    let result = if req["op"] == "plan_tick" {
        let _guard = try_profile_access().ok_or("数据恢复中，请稍后重试")?;
        let ran = run_due_plan(dir, key)?;
        let state = chat::command(dir, &json!({"op":"has_plans"}))?;
        let wait = if onebot::interaction(dir)? {
            json!(60)
        } else {
            state["wait_seconds"].clone()
        };
        Ok(json!({"ran":ran,"has":state["has"],"wait_seconds":wait}))
    } else {
        dispatch(dir, req, key, delta)
    };
    if let Some(event) = event {
        diagnostics::record(dir, event, result.is_ok());
    }
    result
}

fn dispatch(dir: &Path, req: Value, key: &dyn Platform, delta: &Delta<'_>) -> Reply {
    let op = field(&req, "op")?;
    match op {
        "approvals" => return Ok(queue::approvals(dir)),
        "decide" => return queue::decide(dir, &req),
        "append" => return queue::append(dir, field(&req, "turn_id")?, field(&req, "text")?),
        "backup_apply_settings" | "backup_discard_settings" => {
            let _guard = ACCESS
                .try_write()
                .map_err(|_| "当前有任务运行，请稍后再试")?;
            return transfer::decide(dir, &req);
        }
        "backup_restore" | "backup_legacy" | "backup_rollback" => {
            let _guard = ACCESS
                .try_write()
                .map_err(|_| "请先结束生成及媒体任务，再恢复数据")?;
            if bo_channels::command(dir, &json!({"op":"channel_status"}))?["running"] == true {
                return Err("请先停止渠道".into());
            }
            onebot::shutdown(dir);
            return bo_storage::backup::command(dir, &req);
        }
        _ => {}
    }
    let _guard = ACCESS.try_read().map_err(|_| "正在恢复数据，请稍后重试")?;
    let _mode = match op {
        "send" | "avatar_design" | "diary_retry" => {
            Some(onebot::MODE.try_read().map_err(|_| "运行模式正在切换")?)
        }
        _ => None,
    };
    match op {
        "interaction_tunnel" => onebot::tunnel(dir, &req),
        "interaction_start"
        | "interaction_reverse_start"
        | "interaction_stop"
        | "interaction_status" => onebot::control(dir, &req),
        "avatar_design" | "diary_retry" if onebot::interaction(dir)? => {
            Err("仅交互模式不运行内置 Agent".into())
        }
        "avatar_design" => run(conversation::design(dir, &req, key)),
        "send" if onebot::interaction(dir)? => run(onebot::send(dir, &req, delta)),
        "send" => run(conversation::send(dir, &req, key, delta, false)),
        "ai_preview" | "ai_import" => ai_config::command(dir, &req, key),
        "remote_models" | "probe" => {
            let ep = connect(dir, field(&req, "provider_id")?, key)?;
            run(async {
                if op == "remote_models" {
                    Ok(json!(ep.models().await.map_err(|e| catalog_error(&ep, e))?))
                } else if req["purpose"] == "tts" {
                    let model = field(&req, "name")?;
                    let sample = json!({
                        "op":"media_tts", "purpose":"tts", "text":"你好，这是语音测试。",
                        "voice":req["voice"], "format":req["format"]
                    });
                    bo_capabilities::command(dir, &sample, Some(&ep), model).await
                } else if !req["purpose"].is_null() && req["purpose"] != "chat" {
                    Err("请选择聊天或文字转语音测试".into())
                } else {
                    ep.probe(field(&req, "name")?)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({"ok":true}))
                }
            })
        }
        "save_settings" if req.get("runtime_mode").is_some() => {
            let _mode = onebot::MODE
                .try_write()
                .map_err(|_| "请先结束正在运行的 Agent 任务，再切换模式")?;
            let settings = archive::settings(dir, &req)?;
            if settings["runtime_mode"] == "kernel" {
                onebot::shutdown(dir);
            }
            Ok(settings)
        }
        "save_settings" | "get_settings" => archive::settings(dir, &req),
        "diagnostics" => bo_storage::diagnostics::report(dir),
        "tool_history" => archive::history(dir, field(&req, "session_id")?),
        "diaries" => bo_storage::diary::command(dir, &req),
        "diary_retry" => run(conversation::diary(
            dir,
            field(&req, "session_id")?,
            key,
            true,
        )),
        "backup_export" => transfer::export(dir, &req),
        "backup_pending_settings" => bo_storage::backup::preferences::pending(dir),
        "channel_start" => Err("请通过平台启动渠道".into()),
        op if op.starts_with("channel_") => channels::control(dir, &req),
        op if op.starts_with("plugin_") => bo_plugin::command(dir, &req),
        "capture_target" => capture_target(dir, field(&req, "purpose")?),
        "change_plan" => {
            let result = chat::command(dir, &req)?;
            if let Some(run) = result["stop"].as_str() {
                queue::stop(run);
            }
            Ok(json!({"ok":true}))
        }
        "stickers" => chat::stickers::list(dir),
        "add_sticker" => {
            let media = field(&req, "media")?;
            let bytes = bo_capabilities::sticker_bytes(dir, media)?;
            chat::stickers::add(dir, media, field(&req, "label")?, &bytes)
        }
        "remove_sticker" => chat::stickers::remove(dir, field(&req, "id")?),
        "media_stt" | "media_screen" => {
            let purpose = if op == "media_stt" { "stt" } else { "vision" };
            let target = capture_target(dir, purpose)?;
            if target != req["target"] {
                return Err("模型配置已变化，请重新开始".into());
            }
            let ep = connect(dir, field(&target, "id")?, key)?;
            if ep.base_url != target["url"] {
                return Err("目标地址已变化，请重新开始".into());
            }
            run(bo_capabilities::command(
                dir,
                &req,
                Some(&ep),
                field(&target, "model")?,
            ))
        }
        op if op.starts_with("media_") => {
            let selected = match op {
                "media_vision" | "media_tts" | "media_image" => Some(model(
                    dir,
                    field(&req, "purpose")?,
                    req["model_id"].as_str(),
                    key,
                )?),
                _ => None,
            };
            let (endpoint, name) = selected
                .as_ref()
                .map_or((None, ""), |(e, m)| (Some(e), m.as_str()));
            run(bo_capabilities::command(dir, &req, endpoint, name))
        }
        "save_design" | "memory_tick" | "commit" | "context" | "edit_facts" | "recall_memory"
        | "inspect_execution" => Err("内部操作不可直接调用".into()),
        "put_fact" | "delete_fact" if req.get("turn_id").is_some() => {
            Err("不能从管理接口指定工具轮次".into())
        }
        _ => chat::command(dir, &req),
    }
}
