use super::{App, Failure, Login, Vault};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Weak},
};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    #[serde(rename = "channel_status")]
    Status {},
    #[serde(rename = "channel_start")]
    Start {
        mode: Mode,
        ws_url: String,
        listen_port: u16,
        access_token: String,
        allowed_users: Vec<String>,
        reply_groups: bool,
        group_allow_list: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        group_mention_names: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice_replies: Option<bool>,
    },
    #[serde(rename = "channel_stop")]
    Stop {},
    #[serde(rename = "channel_retry")]
    Retry { delivery_id: u64 },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Forward,
    Reverse,
}

// A process-wide channel handler must never keep an old login or its master key alive.
struct ChannelKey(Weak<Login>);
impl bo_session::Platform for ChannelKey {
    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
        let owner = self.0.upgrade()?;
        if owner.revoked.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        bo_session::Platform::seal(&owner.vault, context, plaintext)
    }

    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
        let owner = self.0.upgrade()?;
        if owner.revoked.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        bo_session::Platform::decrypt(&owner.vault, context, envelope)
    }
}

pub fn stop(dir: &Path, vault: &Vault) -> Result<Value, Failure> {
    bo_session::execute(dir, json!({"op":"channel_stop"}), vault, &|_, _| {})
        .map_err(|_| "停止渠道失败，请关闭本机服务")
}

pub fn run(app: &App, login: &Arc<Login>, mut action: Action) -> Result<Value, Failure> {
    let _guard = app.channel.lock().map_err(|_| "渠道暂不可用")?;
    if login.revoked.load(std::sync::atomic::Ordering::Acquire) {
        return Err("请重新登录");
    }
    let mut request = serde_json::to_value(&action).map_err(|_| "参数无效")?;
    if let Action::Start { access_token, .. } = &mut action {
        access_token.zeroize();
        let platform = Arc::new(ChannelKey(Arc::downgrade(login)));
        let result = bo_session::channel(&app.dir, &request, platform);
        if let Value::String(token) = &mut request["accessToken"] {
            token.zeroize();
        }
        result.map_err(|e| match e.as_str() {
            "已有渠道运行，请先停止" => "已有渠道运行，请先停止",
            "请先绑定可用的语音合成模型" => "请先绑定可用的语音合成模型",
            "请输入有效的运行时令牌" => "请输入有效的运行时令牌",
            "白名单须为数组，最多 1024 项" | "白名单只允许正整数号码" => {
                "白名单只允许正整数号码，最多 1024 项"
            }
            _ => "无法启动渠道，请检查本机 ws 或远程 wss 地址、监听端口及令牌",
        })
    } else {
        bo_session::execute(&app.dir, request, &login.vault, &|_, _| {})
            .map_err(|_| "渠道操作失败，请刷新连接和回执状态")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_operations_use_only_known_fields() {
        let request = json!({"op":"channel_start","mode":"reverse","wsUrl":"","listenPort":6199,
            "accessToken":"fixture","allowedUsers":["123"],"replyGroups":false,"groupAllowList":[]});
        let parsed = serde_json::from_value::<Action>(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), request);
        for input in [
            json!({"op":"channel_retry","deliveryId":1,"text":"new"}),
            json!({"op":"send"}),
            json!({"op":"channel_stop","path":"x"}),
        ] {
            assert!(serde_json::from_value::<Action>(input).is_err());
        }
    }
}
