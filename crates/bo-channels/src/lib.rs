//! OneBot v11. The host must register a handler and explicitly start the channel.
#![forbid(unsafe_code)]
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use protocol::Format;

type Handler = dyn Fn(&Path, &str, &str, u64, &str, bool) -> Result<(String, Format), &'static str>
    + Send
    + Sync;
static HANDLER: OnceLock<Arc<Handler>> = OnceLock::new();
const GENERATION_FAILED: &str = "生成失败或回复长度超限";

// Preserve marker handling for the existing trusted host API only.
fn trusted(
    handler: impl Fn(&Path, &str, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Arc<Handler> {
    Arc::new(move |dir, origin, text, _, _, _| {
        handler(dir, origin, text)
            .map(|answer| (answer, Format::Markup))
            .map_err(|_| GENERATION_FAILED)
    })
}

pub fn set_handler(
    f: impl Fn(&Path, &str, &str) -> Result<String, String> + Send + Sync + 'static,
) {
    let _ = HANDLER.set(trusted(f));
}

pub fn command(dir: &Path, req: &Value) -> Result<Value, String> {
    service::command(dir, req, None, false, false)
}

/// Bind a handler to this service instance only. A previous worker cannot acquire
/// credentials from a later login, even when both use the same data directory.
pub fn start_with(
    dir: &Path,
    req: &Value,
    handler: impl Fn(&Path, &str, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    if req["op"] != "channel_start" {
        return Err("启动参数无效".into());
    }
    service::command(dir, req, Some(trusted(handler)), false, false)
}

/// Model output is literal text. Only the host speech callback may provide an audio ID.
pub fn start_session(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    if req["op"] != "channel_start" {
        return Err("启动参数无效".into());
    }
    start_identified_session(
        dir,
        req,
        move |path, source, text, _| chat(path, source, text),
        speech,
    )
}

pub fn start_identified_session(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    start(
        dir,
        req,
        move |d, o, t, s, _| chat(d, o, t, s),
        speech,
        false,
    )
}

/// The host generates only. The transport owns the inbound and confirmed rows.
pub fn start_managed_session(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    start(dir, req, chat, speech, true)
}

fn start(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
    managed: bool,
) -> Result<Value, String> {
    if req["op"] != "channel_start" {
        return Err("启动参数无效".into());
    }
    let voice = req["voiceReplies"] == true;
    let handler: Arc<Handler> = Arc::new(move |dir, origin, text, sender, turn, cacheable| {
        let answer = chat(dir, origin, text, sender, turn).map_err(|_| GENERATION_FAILED)?;
        let format = if voice && cacheable {
            if answer.trim().is_empty() || answer.chars().count() > 2000 {
                return Err("语音回复须为 1 至 2000 字，未投递");
            }
            let id =
                speech(dir, &answer).map_err(|_| "语音合成失败，请检查 TTS 绑定及服务，未投递")?;
            Format::Voice(id)
        } else {
            Format::Text
        };
        Ok((answer, format))
    });
    service::command(dir, req, Some(handler), voice, managed)
}

mod protocol;
mod service;
mod transport;

#[cfg(test)]
mod tests;
