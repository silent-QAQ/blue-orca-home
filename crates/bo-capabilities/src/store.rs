use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    AnimationDecoder, ImageDecoder, ImageFormat, ImageReader, Limits, codecs::gif::GifDecoder,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

const MIB: usize = 1024 * 1024;
pub(crate) const IMAGE: usize = 4 * MIB;
pub(crate) const AUDIO: usize = 12 * MIB;
const VOICE: &str = "media/tts/voice";
const OUTPUT: &str = "media/imagegen/images";
const UPLOAD: &str = "media/uploads";
const INVALID: &str = "媒体引用无效或已失效";
const IO_ERROR: &str = "无法读写媒体，请检查存储空间与访问权限";

pub(crate) fn decode(data: &str, max: usize) -> Result<Vec<u8>, String> {
    if data.len() > max.div_ceil(3) * 4 {
        return Err("媒体超过大小上限".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "媒体 Base64 无效")?;
    if bytes.is_empty() || bytes.len() > max {
        return Err("媒体为空或超过大小上限".into());
    }
    Ok(bytes)
}

fn image_type(bytes: &[u8], declared: &str) -> Result<(&'static str, &'static str), String> {
    if bytes.len() > IMAGE {
        return Err("单张图片不能超过 4 MiB".into());
    }
    let format = image::guess_format(bytes).map_err(|_| "无法识别图片格式")?;
    let info = match format {
        ImageFormat::Png => ("png", "image/png"),
        ImageFormat::Jpeg => ("jpg", "image/jpeg"),
        ImageFormat::WebP => ("webp", "image/webp"),
        ImageFormat::Gif => ("gif", "image/gif"),
        _ => return Err("只支持 PNG、JPEG、WebP、GIF 图片".into()),
    };
    let mime = declared.split(';').next().unwrap_or_default().trim();
    if !(mime.is_empty()
        || mime == "application/octet-stream"
        || mime.eq_ignore_ascii_case(info.1)
        || info.0 == "jpg" && mime.eq_ignore_ascii_case("image/jpg"))
    {
        return Err("声明的媒体类型与图片内容不匹配".into());
    }
    const BAD: &str = "图片损坏或解码内存超限";
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (w, h) = reader().into_dimensions().map_err(|_| BAD)?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 || u64::from(w) * u64::from(h) > 16_777_216 {
        return Err("图片尺寸超限，单边最多 8192 像素，总计最多 16777216 像素".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * MIB as u64);
    if format == ImageFormat::Gif {
        if !bytes.ends_with(b";") {
            return Err(BAD.into());
        }
        let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(|_| BAD)?;
        decoder.set_limits(limits).map_err(|_| BAD)?;
        let max_frames = (32_000_000 / (u64::from(w) * u64::from(h))).min(300) as usize;
        let mut frames = decoder.into_frames();
        frames.next().ok_or(BAD)?.map_err(|_| BAD)?;
        for _ in 1..max_frames {
            match frames.next() {
                Some(frame) => {
                    frame.map_err(|_| BAD)?;
                }
                None => return Ok(info),
            }
        }
        if frames.next().is_some() {
            return Err("GIF 帧数或总像素数超限".into());
        }
        return Ok(info);
    }
    let mut r = reader();
    r.limits(limits);
    r.decode().map_err(|_| BAD)?;
    Ok(info)
}

fn token(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn category(folder: &str) -> Option<&'static str> {
    match folder {
        VOICE => Some("voice"),
        OUTPUT => Some("generated"),
        _ if folder.strip_prefix("media/uploads/").is_some_and(token) => Some("upload"),
        _ => None,
    }
}
fn allowed(id: &str) -> Result<(&str, &str, &str), String> {
    let (folder, file) = id.rsplit_once('/').ok_or(INVALID)?;
    let (stem, ext) = file.rsplit_once('.').ok_or(INVALID)?;
    let kind = category(folder).ok_or(INVALID)?;
    let supported = if kind == "voice" {
        matches!(ext, "wav" | "mp3" | "ogg")
    } else {
        matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif")
    };
    if !token(stem) || !supported {
        return Err(INVALID.into());
    }
    Ok((folder, kind, ext))
}

// Resolve each component before creating a child. A symlink or junction must never
// give a writer access outside the private tree, including during first import.
fn directory(dir: &Path, folder: &str, create: bool) -> Result<PathBuf, String> {
    let mut path = dir.canonicalize().map_err(|_| IO_ERROR)?;
    for part in folder.split('/') {
        if !token(part) {
            return Err(INVALID.into());
        }
        path.push(part);
        if create
            && let Err(e) = fs::create_dir(&path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(IO_ERROR.into());
        }
        if path.canonicalize().map_err(|_| INVALID)? != path || !path.is_dir() {
            return Err(INVALID.into());
        }
    }
    Ok(path)
}
pub fn sticker_bytes(dir: &Path, id: &str) -> Result<Vec<u8>, String> {
    bytes_of(dir, id, true).map(|(bytes, _)| bytes)
}

fn bytes_of(dir: &Path, id: &str, image_only: bool) -> Result<(Vec<u8>, &'static str), String> {
    let (folder, kind, _) = allowed(id)?;
    if image_only && kind == "voice" {
        return Err("请选择图片".into());
    }
    let file = directory(dir, folder, false)?.join(id.rsplit('/').next().ok_or(INVALID)?);
    if file.canonicalize().map_err(|_| INVALID)? != file || !file.is_file() {
        return Err(INVALID.into());
    }
    let limit = if kind == "voice" { AUDIO } else { IMAGE };
    let mut bytes = Vec::new();
    fs::File::open(file)
        .map_err(|_| INVALID)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| IO_ERROR)?;
    if bytes.len() > limit {
        return Err("媒体超过大小上限".into());
    }
    let mime = validated_mime(id, &bytes)?;
    Ok((bytes, mime))
}

pub(crate) fn validated_mime(id: &str, bytes: &[u8]) -> Result<&'static str, String> {
    let (_, kind, ext) = allowed(id)?;
    let (detected, mime) = if kind == "voice" {
        audio_type(bytes)?
    } else {
        image_type(bytes, "")?
    };
    if detected != ext && !(detected == "jpg" && ext == "jpeg") {
        return Err(INVALID.into());
    }
    Ok(mime)
}

pub(crate) fn read_encoded(dir: &Path, id: &str) -> Result<Value, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (bytes, mime) = bytes_of(dir, id, false)?;
    let mut response = json!({"id":id,"mime":mime,"bytes":bytes.len()});
    response["data"] = Value::String(STANDARD.encode(bytes));
    Ok(response)
}

pub(crate) fn open(dir: &Path, id: &str) -> Result<Value, String> {
    let (bytes, mime) = bytes_of(dir, id, false)?;
    Ok(json!({"id":id,"mime":mime,"bytes":bytes.len()}))
}
fn entries(dir: &Path, folder: &str, out: &mut Vec<(u128, String, u64)>) -> Result<(), String> {
    if !dir.join(folder).exists() {
        return Ok(());
    }
    let path = directory(dir, folder, false)?;
    for item in fs::read_dir(path).map_err(|_| IO_ERROR)?.flatten() {
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(ty) = item.file_type() else { continue };
        let id = format!("{folder}/{name}");
        if folder == UPLOAD && ty.is_dir() && token(&name) {
            entries(dir, &id, out)?;
        } else if ty.is_file()
            && allowed(&id).is_ok()
            && let Ok(m) = item.metadata()
        {
            let time = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .unwrap_or_default()
                .as_millis();
            out.push((time, id, m.len()));
        }
    }
    Ok(())
}
pub(crate) fn list(dir: &Path, offset: usize) -> Result<Value, String> {
    let mut all = Vec::new();
    for folder in [VOICE, OUTPUT, UPLOAD] {
        entries(dir, folder, &mut all)?;
    }
    all.sort_unstable_by(|a, b| b.cmp(a));
    let total = all.len();
    let items: Vec<_> = all
        .into_iter()
        .skip(offset)
        .take(50)
        .map(|(ts, id, n)| {
            let kind = id.rsplit_once('/').and_then(|(folder, _)| category(folder));
            json!({"id":id,"time":ts,"bytes":n,"kind":kind})
        })
        .collect();
    Ok(json!({"items":items,"total":total}))
}
fn save(dir: &Path, folder: &str, ext: &str, bytes: &[u8]) -> Result<Value, String> {
    let voice = folder == VOICE;
    let tag = if voice { "voice" } else { "img" };
    let name = format!(
        "{}{}.{}",
        if voice { "say-" } else { "" },
        Uuid::new_v4(),
        ext
    );
    let id = format!("{folder}/{name}");
    allowed(&id)?;
    let path = directory(dir, folder, true)?;
    let tmp = path.join(format!("{name}.part"));
    let mut file = fs::File::create_new(&tmp).map_err(|_| IO_ERROR)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if result
        .and_then(|_| fs::rename(&tmp, path.join(&name)))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
        return Err(IO_ERROR.into());
    }
    if voice {
        let mut voices = Vec::new();
        entries(dir, VOICE, &mut voices)?;
        voices.sort_unstable_by(|a, b| b.cmp(a));
        for (_, old, _) in voices
            .into_iter()
            .filter(|(_, other, _)| other != &id)
            .skip(199)
        {
            if let Some((_, base)) = old.rsplit_once('/') {
                fs::remove_file(path.join(base)).map_err(|_| IO_ERROR)?;
            }
        }
    }
    Ok(json!({"id":id,"marker":format!("[[{tag}:{id}]]"),"bytes":bytes.len()}))
}
pub(crate) fn save_image(
    dir: &Path,
    session: Option<&str>,
    bytes: &[u8],
    mime: &str,
) -> Result<Value, String> {
    let (ext, _) = image_type(bytes, mime)?;
    let folder = match session {
        Some(id) if token(id) => format!("{UPLOAD}/{id}"),
        Some(_) => return Err("上传会话标识无效".into()),
        None => OUTPUT.to_owned(),
    };
    save(dir, &folder, ext, bytes)
}
pub(crate) fn audio_type(b: &[u8]) -> Result<(&'static str, &'static str), String> {
    if b.len() <= 12 || b.len() > AUDIO {
        return Err("音频为空或超过 12 MiB".into());
    }
    if b.starts_with(b"RIFF")
        && b[8..12] == *b"WAVE"
        && b.len() > 44
        && b.windows(4).any(|s| s == b"data")
    {
        Ok(("wav", "audio/wav"))
    } else if b.starts_with(b"OggS") && b.len() > 27 {
        Ok(("ogg", "audio/ogg"))
    } else if b.starts_with(b"ID3") || b[0] == 0xff && b[1] & 0xe0 == 0xe0 && b[1] & 6 != 0 {
        Ok(("mp3", "audio/mpeg"))
    } else {
        Err("音频格式不支持，请选择 WAV、MP3 或 OGG".into())
    }
}
pub(crate) fn save_audio(dir: &Path, b: &[u8]) -> Result<Value, String> {
    save(dir, VOICE, audio_type(b)?.0, b)
}

fn part(bytes: &[u8], mime: &str) -> Value {
    json!({"type":"image_url","image_url":{"url":format!("data:{mime};base64,{}",STANDARD.encode(bytes))}})
}
pub(crate) fn remote_part(bytes: &[u8], declared: &str) -> Result<Value, String> {
    let (bytes, mime) = vision_bytes(bytes, image_type(bytes, declared)?.1)?;
    Ok(part(&bytes, mime))
}

fn vision_bytes<'a>(
    bytes: &'a [u8],
    mime: &'static str,
) -> Result<(std::borrow::Cow<'a, [u8]>, &'static str), String> {
    if mime != "image/gif" {
        return Ok((bytes.into(), mime));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Gif);
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * MIB as u64);
    reader.limits(limits);
    let first = reader.decode().map_err(|_| "无法读取 GIF 首帧")?;
    let mut png = Cursor::new(Vec::new());
    first
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| "无法转换 GIF 首帧")?;
    let png = png.into_inner();
    if png.len() > IMAGE {
        return Err("GIF 首帧转换后超过 4 MiB".into());
    }
    Ok((png.into(), "image/png"))
}
/// Resolve only current-turn IDs on a blocking worker. Persist markers, never this result.
pub fn image_parts(dir: &Path, ids: &[String]) -> Result<Vec<Value>, String> {
    if ids.len() > 16 {
        return Err("每轮最多 16 张图片".into());
    }
    let mut total = 0;
    let mut parts = Vec::with_capacity(ids.len());
    for id in ids {
        let (bytes, mime) = bytes_of(dir, id, true)?;
        let (bytes, mime) = vision_bytes(&bytes, mime)?;
        total += bytes.len();
        if total > 16 * MIB {
            return Err("每轮图片合计不能超过 16 MiB".into());
        }
        parts.push(part(&bytes, mime));
    }
    Ok(parts)
}
