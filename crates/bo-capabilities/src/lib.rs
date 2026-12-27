//! Built-in media and web capabilities. No network access on initialization.
#![forbid(unsafe_code)]
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub mod browser;
mod net;
mod store;
#[cfg(test)]
mod tests;
mod web;

use bo_llm::Endpoint;
pub use net::{
    PluginHttpError, plugin_domain, plugin_https_get, public_media,
    public_url as public_url_for_host,
};
use serde_json::{Value, json};
use std::{future::Future, path::Path};
pub use store::image_parts;
pub use store::sticker_bytes;
use store::{AUDIO, IMAGE};
use tokio::sync::Semaphore;

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    static WORKER: Semaphore = Semaphore::const_new(1);
    let permit = WORKER.acquire().await.map_err(|_| "媒体服务已关闭")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        job()
    })
    .await
    .map_err(|_| "媒体处理未完成")?
}
fn field<'a>(req: &'a Value, key: &str, default: &'a str) -> &'a str {
    req[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
}
fn input<'a>(req: &'a Value, key: &str, max: usize) -> Result<&'a str, String> {
    let s = field(req, key, "");
    if s.is_empty() || s.chars().count() > max {
        return Err(format!("请输入 1 至 {max} 个字符"));
    }
    Ok(s)
}
fn data_uri(s: &str) -> Result<(&str, &str), String> {
    if let Some(raw) = s.strip_prefix("data:") {
        raw.split_once(";base64,")
            .ok_or_else(|| "媒体 data URI 无效".into())
    } else {
        Ok(("", s))
    }
}
async fn picture<F, Fut>(dir: &Path, response: Value, get: F) -> Result<Value, String>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<net::Payload, String>>,
{
    let item = &response["data"][0];
    let encoded = field(item, "b64_json", "");
    let url = field(item, "url", "");
    let dir = dir.to_owned();
    if !encoded.is_empty() || url.starts_with("data:") {
        let data = if encoded.is_empty() { url } else { encoded }.to_owned();
        drop(response);
        blocking(move || {
            let (mime, b64) = data_uri(&data)?;
            store::save_image(&dir, None, &store::decode(b64, IMAGE)?, mime)
        })
        .await
    } else {
        if url.is_empty() {
            return Err("绘图结果缺少图片或下载地址".into());
        }
        let address = net::public_url(url)?;
        let payload = get(address.into()).await?;
        blocking(move || store::save_image(&dir, None, &payload.bytes, &payload.mime)).await
    }
}
fn audio(payload: net::Payload) -> Result<Vec<u8>, String> {
    if payload.mime.contains("json") || payload.bytes.first() == Some(&b'{') {
        let response: Value =
            serde_json::from_slice(&payload.bytes).map_err(|_| "语音结果不是有效 JSON")?;
        let s = [
            "/audio",
            "/audio_content",
            "/data",
            "/result",
            "/data/audio",
            "/data/audio_content",
            "/result/audio",
        ]
        .into_iter()
        .find_map(|key| response.pointer(key).and_then(Value::as_str))
        .ok_or("语音结果未包含音频")?;
        return store::decode(data_uri(s)?.1, AUDIO);
    }
    if payload.mime.starts_with("audio/pcm") {
        let n = payload.bytes.len();
        if n == 0 || n > AUDIO - 44 || !n.is_multiple_of(2) {
            return Err("PCM 音频长度无效".into());
        }
        return Ok(wav(payload.bytes, 24000));
    }
    Ok(payload.bytes)
}
// Mono, signed 16-bit little endian; the caller bounds the size and sample rate.
fn wav(pcm: Vec<u8>, rate: u32) -> Vec<u8> {
    let n = pcm.len();
    let mut bytes = Vec::with_capacity(44 + n);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + n as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(b"\x02\0\x10\0data");
    bytes.extend_from_slice(&(n as u32).to_le_bytes());
    bytes.extend(pcm);
    bytes
}
fn object(payload: net::Payload) -> Result<Value, String> {
    serde_json::from_slice(&payload.bytes).map_err(|_| "模型响应不是有效 JSON".into())
}
async fn vision(dir: &Path, req: &Value, ep: &Endpoint, model: &str) -> Result<Value, String> {
    let url = field(req, "url", "");
    let mut image = if req["op"] == "media_screen" {
        let data = req["data"]
            .as_str()
            .filter(|d| d.len() <= IMAGE.div_ceil(3) * 4)
            .ok_or("屏幕图像无效")?
            .to_owned();
        blocking(move || store::remote_part(&store::decode(&data, IMAGE)?, "image/jpeg")).await?
    } else if !url.is_empty() {
        if req["allow_remote"] != true {
            return Err("请先确认将下载这张公网图片并发给识图模型".into());
        }
        let payload = net::download(url, IMAGE, false).await?;
        blocking(move || store::remote_part(&payload.bytes, &payload.mime)).await?
    } else {
        let dir = dir.to_owned();
        let id = input(req, "id", 320)?.to_owned();
        blocking(move || {
            image_parts(&dir, &[id])?
                .pop()
                .ok_or_else(|| "请选择图片".into())
        })
        .await?
    };
    let detail = field(req, "detail", "auto");
    if !matches!(detail, "low" | "high" | "auto") {
        return Err("识图精度无效".into());
    }
    image["image_url"]["detail"] = json!(detail);
    let question = field(req, "text", "请描述这张图片中的内容。");
    if question.chars().count() > 4000 {
        return Err("识图问题最多 4000 字".into());
    }
    let body = json!({"model":model,"stream":false,"messages":[{"role":"user","content":[{"type":"text","text":question},image]}]});
    let response = object(net::post(ep, "chat/completions", body, 512 * 1024).await?)?;
    let text = field(&response["choices"][0]["message"], "content", "");
    if text.is_empty() {
        return Err("识图服务没有返回文字".into());
    }
    Ok(json!({"text":text.chars().take(16000).collect::<String>()}))
}

/// Model selection and decryption are handled by the host, never by URLs in the payload.
pub async fn command(
    dir: &Path,
    req: &Value,
    endpoint: Option<&Endpoint>,
    model: &str,
) -> Result<Value, String> {
    static REQUESTS: Semaphore = Semaphore::const_new(4);
    let _permit = REQUESTS
        .try_acquire()
        .map_err(|_| "媒体任务繁忙，请稍后再试")?;
    let dir = dir.to_owned();
    let configured = |purpose: &str| {
        if req["purpose"] != purpose {
            return Err("模型用途与操作不符".to_owned());
        }
        endpoint
            .filter(|_| !model.trim().is_empty())
            .ok_or_else(|| "请先启用并绑定对应用途的模型".to_owned())
    };
    match field(req, "op", "") {
        "media_import" => {
            let data = req["data"].as_str().ok_or("请选择图片")?;
            if data.len() > IMAGE.div_ceil(3) * 4 {
                return Err("单张图片不能超过 4 MiB".into());
            }
            let data = data.to_owned();
            let session = field(req, "session", "local").to_owned();
            let mime = field(req, "mime", "").to_owned();
            blocking(move || {
                store::save_image(&dir, Some(&session), &store::decode(&data, IMAGE)?, &mime)
            })
            .await
        }
        "media_list" => {
            let offset = req["offset"]
                .as_u64()
                .unwrap_or_default()
                .min(usize::MAX as u64) as usize;
            blocking(move || store::list(&dir, offset)).await
        }
        "media_open" => {
            let id = input(req, "id", 320)?.to_owned();
            let include_data = req["data"] == true;
            blocking(move || {
                if include_data {
                    store::read_encoded(&dir, &id)
                } else {
                    store::open(&dir, &id)
                }
            })
            .await
        }
        "media_tts" => {
            let ep = configured("tts")?;
            let text = input(req, "text", 2000)?;
            // Dafeiyu's speech models use a different voice catalogue.
            let default_voice =
                if model.to_ascii_lowercase().contains("dafeiyu") || model.contains("大肥鱼") {
                    "deepseek"
                } else {
                    "alloy"
                };
            let voice = field(req, "voice", default_voice);
            if voice.len() > 128 || voice.chars().any(char::is_control) {
                return Err("音色名称无效".into());
            }
            let format = field(req, "format", "wav");
            if !matches!(format, "wav" | "mp3" | "ogg") {
                return Err("请选择 WAV、MP3 或 OGG".into());
            }
            let body = json!({"model":model,"input":text,"voice":voice,"response_format":format});
            let payload = net::post(ep, "audio/speech", body, AUDIO.div_ceil(3) * 4 + 4096).await?;
            blocking(move || store::save_audio(&dir, &audio(payload)?)).await
        }
        "media_stt" => {
            let ep = configured("stt")?;
            let raw = store::decode(field(req, "data", ""), AUDIO)?;
            // OneBot supplies a file; microphone clients supply 16 kHz PCM or WAV.
            let audio = if req["encoded_audio"] == true || raw.starts_with(b"RIFF") {
                raw
            } else {
                if !raw.len().is_multiple_of(2) {
                    return Err("录音采样不完整".into());
                }
                wav(raw, 16000)
            };
            let payload = net::transcribe(ep, model, audio, field(req, "language", "auto")).await?;
            let response = object(payload)?;
            let text = field(&response, "text", "");
            if text.is_empty() || text.chars().count() > 16000 {
                return Err("未识别到有效语音，请重新说话".into());
            }
            Ok(json!({"text":text}))
        }
        "media_vision" | "media_screen" => vision(&dir, req, configured("vision")?, model).await,
        "media_image" => {
            let ep = configured("image")?;
            let prompt = input(req, "text", 4000)?;
            let size = field(req, "size", "1024x1024");
            if !matches!(
                size,
                "256x256" | "512x512" | "1024x1024" | "1536x1024" | "1024x1536" | "auto"
            ) {
                return Err("不支持该绘图尺寸".into());
            }
            let body = json!({"model":model,"prompt":prompt,"size":size,"n":1});
            let payload = net::post(
                ep,
                "images/generations",
                body,
                IMAGE.div_ceil(3) * 4 + 65536,
            )
            .await?;
            let response = blocking(move || object(payload)).await?;
            picture(&dir, response, |url| async move {
                net::download(&url, IMAGE, false).await
            })
            .await
        }
        "media_search" => {
            web::search(
                input(req, "text", 500)?,
                req["count"].as_u64().unwrap_or(8).clamp(1, 10) as usize,
            )
            .await
        }
        "media_read" => {
            web::read(
                input(req, "url", 8192)?,
                req["max_chars"].as_u64().unwrap_or(5000).clamp(1, 12000) as usize,
            )
            .await
        }
        _ => Err("未知媒体操作".into()),
    }
}
