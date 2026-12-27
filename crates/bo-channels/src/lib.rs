//! OneBot v11. The host must register a handler and explicitly start the channel.
#![forbid(unsafe_code)]
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use protocol::Format;

type Handler = dyn Fn(&Path, &str, &str, u64, &str, bool, &[String]) -> Result<(MediaAnswer, Format), &'static str>
    + Send
    + Sync;
type Transcriber = dyn Fn(&Path, &[u8]) -> Result<String, String> + Send + Sync;
type ImageImporter = dyn Fn(&Path, &[u8]) -> Result<String, String> + Send + Sync;
static HANDLER: OnceLock<Arc<Handler>> = OnceLock::new();
const GENERATION_FAILED: &str = "生成失败或回复长度超限";

pub struct MediaAnswer {
    pub text: String,
    pub image_description: Option<String>,
}

impl From<String> for MediaAnswer {
    fn from(text: String) -> Self {
        Self {
            text,
            image_description: None,
        }
    }
}

// Preserve marker handling for the existing trusted host API only.
fn trusted(
    handler: impl Fn(&Path, &str, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Arc<Handler> {
    Arc::new(move |dir, origin, text, _, _, _, _| {
        handler(dir, origin, text)
            .map(|answer| (answer.into(), Format::Markup))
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
        move |d, o, t, s, _, _| chat(d, o, t, s).map(Into::into),
        speech,
        false,
        None,
        None,
    )
}

/// The host generates only. The transport owns the inbound and confirmed rows.
pub fn start_managed_session(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    start(
        dir,
        req,
        move |d, o, t, s, id, _| chat(d, o, t, s, id).map(Into::into),
        speech,
        true,
        None,
        None,
    )
}

/// Start a managed session with an optional OneBot record transcriber. The
/// transport owns fetching and validating the record; this callback only sees
/// bounded audio bytes.
pub fn start_managed_session_with_transcriber(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str) -> Result<String, String> + Send + Sync + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
    transcriber: impl Fn(&Path, &[u8]) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    start(
        dir,
        req,
        move |d, o, t, s, id, _| chat(d, o, t, s, id).map(Into::into),
        speech,
        true,
        Some(Arc::new(transcriber)),
        None,
    )
}

pub fn start_managed_session_with_media(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str, &[String]) -> Result<MediaAnswer, String>
    + Send
    + Sync
    + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
    transcriber: impl Fn(&Path, &[u8]) -> Result<String, String> + Send + Sync + 'static,
    image_importer: impl Fn(&Path, &[u8]) -> Result<String, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    start(
        dir,
        req,
        chat,
        speech,
        true,
        Some(Arc::new(transcriber)),
        Some(Arc::new(image_importer)),
    )
}

fn start(
    dir: &Path,
    req: &Value,
    chat: impl Fn(&Path, &str, &str, u64, &str, &[String]) -> Result<MediaAnswer, String>
    + Send
    + Sync
    + 'static,
    speech: impl Fn(&Path, &str) -> Result<String, String> + Send + Sync + 'static,
    managed: bool,
    transcriber: Option<Arc<Transcriber>>,
    image_importer: Option<Arc<ImageImporter>>,
) -> Result<Value, String> {
    if req["op"] != "channel_start" {
        return Err("启动参数无效".into());
    }
    let voice = req["voiceReplies"] == true;
    let handler: Arc<Handler> =
        Arc::new(move |dir, origin, text, sender, turn, cacheable, images| {
            let generated =
                chat(dir, origin, text, sender, turn, images).map_err(|_| GENERATION_FAILED)?;
            let answer = &generated.text;
            let face = managed.then(|| protocol::trailing_face(answer)).flatten();
            let spoken = face.map_or(answer.as_str(), |(body, _)| body);
            let format = if managed && protocol::trailing_sticker(answer).is_some() {
                Format::Managed
            } else if voice && cacheable && !face.is_some_and(|(body, _)| body.is_empty()) {
                if spoken.trim().is_empty() || spoken.chars().count() > 2000 {
                    return Err("语音回复须为 1 至 2000 字，未投递");
                }
                let id = speech(dir, spoken)
                    .map_err(|_| "语音合成失败，请检查 TTS 绑定及服务，未投递")?;
                Format::Voice(id)
            } else if managed {
                Format::Managed
            } else {
                Format::Text
            };
            Ok((generated, format))
        });
    service::command_with_media(
        dir,
        req,
        Some(handler),
        voice,
        managed,
        transcriber,
        image_importer,
    )
}

mod protocol;
mod service;
mod transport;

#[cfg(test)]
mod tests;
