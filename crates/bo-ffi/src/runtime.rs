use serde_json::Value;
use std::path::Path;

#[uniffi::export(callback_interface)]
pub trait MobileBridge: Send + Sync {
    fn plan_started(&self, turn_id: String) -> bool;
    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>>;
    fn unseal(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>>;
    fn delta(&self, text: String, reasoning: String);
    fn browser_request(&self, request: String) -> Option<String>;
    fn linux_request(&self, request: String) -> Option<String>;
}
struct Mobile(Box<dyn MobileBridge>);
#[cfg(target_os = "android")]
impl bo_session::WebView for Mobile {
    fn browser_request(&self, request: String) -> Option<String> {
        self.0.browser_request(request)
    }
}
impl bo_session::Platform for Mobile {
    fn linux_request(&self, request: String) -> Option<String> {
        self.0.linux_request(request)
    }
    fn plan_started(&self, turn_id: &str) -> bool {
        self.0.plan_started(turn_id.into())
    }
    #[cfg(target_os = "android")]
    fn webview(&self) -> Option<&dyn bo_session::WebView> {
        Some(self)
    }
    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
        self.0.seal(context, plaintext)
    }

    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
        self.0.unseal(context, envelope)
    }
}
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CommandError {
    #[error("{reason}")]
    Failed { reason: String },
}
fn request(path: &str, raw: &str, bridge: Mobile) -> Result<String, String> {
    let dir = Path::new(path);
    if !dir.is_absolute() || raw.len() > 8 * 1024 * 1024 {
        return Err("请求过大或数据目录无效".into());
    }
    let req: Value = serde_json::from_str(raw).map_err(|_| "请求格式无效")?;
    if raw.len() > 512 * 1024
        && !matches!(
            req["op"].as_str(),
            Some(
                "media_import" | "media_stt" | "media_screen" | "plugin_install" | "plugin_update"
            )
        )
    {
        return Err("请求过大".into());
    }
    let result = if req["op"] == "channel_start" {
        bo_session::channel(dir, &req, std::sync::Arc::new(bridge))?
    } else {
        bo_session::execute(dir, req, &bridge, &|a, b| {
            bridge.0.delta(a.into(), b.into())
        })?
    };
    Ok(result.to_string())
}
#[uniffi::export]
pub fn run_command(
    path: String,
    raw: String,
    bridge: Box<dyn MobileBridge>,
) -> Result<String, CommandError> {
    request(&path, &raw, Mobile(bridge)).map_err(|reason| CommandError::Failed { reason })
}
#[uniffi::export]
pub fn cancel_turn(id: String) {
    bo_session::stop(&id);
}
