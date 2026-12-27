use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{collections::HashSet, fs::File, io::Read, path::Path};
use url::Url;

pub(crate) struct Config {
    pub url: Option<String>,
    pub port: u16,
    pub bearer: String,
    users: HashSet<u64>,
    groups: HashSet<u64>,
    group_names: Vec<String>,
}

fn group_names(value: &Value) -> Result<Vec<String>, &'static str> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    const INVALID: &str = "点名称呼最多 8 个，每个限 2 至 24 个文字或数字";
    value
        .as_array()
        .filter(|v| v.len() <= 8)
        .ok_or(INVALID)?
        .iter()
        .map(|v| {
            let name = v.as_str().ok_or(INVALID)?.trim();
            if !(2..=24).contains(&name.chars().count()) || !name.chars().all(char::is_alphanumeric)
            {
                return Err(INVALID);
            }
            Ok(name.to_owned())
        })
        .collect()
}

fn calls_name(text: &str, name: &str) -> bool {
    text.strip_prefix(name).is_some_and(|rest| {
        let rest = rest.trim_start_matches([' ', '\t']);
        rest.is_empty()
            || rest.starts_with(['，', ',', '：', ':', '！', '!', '？', '?', '、', '。'])
    })
}

pub(crate) fn id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| *n != 0)
}

fn allowed(list: &Value) -> Result<HashSet<u64>, &'static str> {
    if list.is_null() {
        return Ok(HashSet::new());
    }
    list.as_array()
        .filter(|v| v.len() <= 1024)
        .ok_or("白名单须为数组，最多 1024 项")?
        .iter()
        .map(|n| id(n).ok_or("白名单只允许正整数号码"))
        .collect()
}

impl Config {
    pub fn parse(req: &Value) -> Result<Self, &'static str> {
        let token = req["accessToken"]
            .as_str()
            .filter(|s| (1..=1024).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or("请输入有效的运行时令牌")?;
        let (url, port) = match req["mode"].as_str() {
            Some("forward") => {
                let endpoint = req["wsUrl"]
                    .as_str()
                    .filter(|s| s.len() <= 2048)
                    .ok_or("请输入连接地址")?;
                let url = Url::parse(endpoint).map_err(|_| "连接地址无效")?;
                let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
                if !(url.scheme() == "wss" || (url.scheme() == "ws" && local))
                    || url.host().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                    || url.port() == Some(0)
                {
                    return Err("请使用本机 ws 或远程 wss 地址，地址不能包含凭据、参数或片段");
                }
                (Some(url.to_string()), 0)
            }
            Some("reverse") => (
                None,
                req["listenPort"]
                    .as_u64()
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|n| *n > 0)
                    .ok_or("监听端口应为 1–65535")?,
            ),
            _ => return Err("请选择正向或反向连接"),
        };
        Ok(Self {
            url,
            port,
            bearer: format!("Bearer {token}"),
            users: allowed(&req["allowedUsers"])?,
            groups: if req["replyGroups"] == true {
                allowed(&req["groupAllowList"])?
            } else {
                HashSet::new()
            },
            group_names: group_names(&req["groupMentionNames"])?,
        })
    }

    pub fn restore_target(&self, source: &str) -> Option<(u64, Peer)> {
        let mut fields = source.split(':');
        if fields.next()? != "onebot" {
            return None;
        }
        let bot = fields.next()?.parse().ok()?;
        let kind = fields.next()?;
        let number = fields.next()?.parse().ok()?;
        if fields.next().is_some() {
            return None;
        }
        let peer = match kind {
            "private" if self.users.contains(&number) => Peer::Private(number),
            "group" if self.groups.contains(&number) => Peer::Group(number),
            _ => return None,
        };
        Some((bot, peer))
    }

    pub fn incoming(&self, bot: u64, v: &Value) -> Option<Incoming> {
        if v["post_type"] != "message" || id(&v["self_id"])? != bot {
            return None;
        }
        let sender = id(&v["user_id"])?;
        if sender == bot {
            return None;
        }
        let peer = match v["message_type"].as_str()? {
            "private" if self.users.contains(&sender) => Peer::Private(sender),
            "group" => {
                let group = id(&v["group_id"])?;
                if !self.groups.contains(&group) {
                    return None;
                }
                Peer::Group(group)
            }
            _ => return None,
        };
        let mid = &v["message_id"];
        let message_id = mid.as_i64().or_else(|| mid.as_str()?.parse().ok())?;
        let (text, mentioned, records, images) = decode_message(&v["message"], bot)?;
        let text = text.trim();
        let mentioned = mentioned
            || (matches!(peer, Peer::Group(_))
                && self.group_names.iter().any(|name| calls_name(text, name)));
        let text = if text.is_empty() && mentioned && matches!(peer, Peer::Group(_)) {
            "[点名]"
        } else {
            text
        };
        if text.is_empty() || text.len() > 32768 {
            return None;
        }
        let source = match peer {
            Peer::Private(n) => format!("onebot:{bot}:private:{n}"),
            Peer::Group(n) => format!("onebot:{bot}:group:{n}"),
        };
        Some(Incoming {
            sender,
            peer,
            source,
            message_id,
            text: text.into(),
            mentioned,
            records,
            images,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Peer {
    Private(u64),
    Group(u64),
}

#[derive(Clone)]
pub(crate) struct Incoming {
    pub sender: u64,
    pub peer: Peer,
    pub source: String,
    pub message_id: i64,
    pub text: String,
    pub mentioned: bool,
    /// OneBot record identifiers. They are passed back to get_record; they
    /// are never interpreted as local paths.
    pub records: Vec<String>,
    pub images: Vec<String>,
}

fn record(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 2048 || value.bytes().any(|b| b.is_ascii_control()) {
        None
    } else {
        Some(value.to_owned())
    }
}

fn face_name(id: &str) -> Option<&'static str> {
    match id {
        "14" => Some("微笑"),
        "13" => Some("呲牙"),
        "76" => Some("赞"),
        "78" => Some("握手"),
        "63" => Some("玫瑰"),
        "66" => Some("爱心"),
        _ => None,
    }
}

fn incoming_face(id: &str) -> String {
    if let Some(name) = face_name(id) {
        format!("[QQ表情：{name}]")
    } else if !id.is_empty() && id.len() <= 8 && id.bytes().all(|b| b.is_ascii_digit()) {
        format!("[QQ表情：{id}]")
    } else {
        "[表情]".to_owned()
    }
}

// Managed replies may select one known face, never a local media path.
pub(crate) fn trailing_sticker(text: &str) -> Option<(&str, &str)> {
    let (body, id) = text
        .trim_end()
        .strip_suffix("]]")?
        .rsplit_once("[[sticker:")?;
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some((body.trim_end(), id))
}

pub(crate) fn trailing_face(text: &str) -> Option<(&str, &str)> {
    let (body, id) = text.trim_end().strip_suffix("]]")?.rsplit_once("[[face:")?;
    face_name(id)?;
    Some((body.trim_end(), id))
}

fn decode_message(value: &Value, bot: u64) -> Option<(String, bool, Vec<String>, Vec<String>)> {
    let mut text = String::new();
    let mut at = false;
    let mut records = Vec::new();
    let mut images = Vec::new();
    if let Some(parts) = value.as_array() {
        for seg in parts {
            match seg["type"].as_str()? {
                "text" => text.push_str(seg["data"]["text"].as_str()?),
                "at" => at |= id(&seg["data"]["qq"]) == Some(bot),
                "face" => {
                    let value = &seg["data"]["id"];
                    if let Some(n) = value.as_u64() {
                        text.push_str(&incoming_face(&n.to_string()));
                    } else {
                        text.push_str(&incoming_face(value.as_str().unwrap_or_default()));
                    }
                }
                "image" => {
                    text.push_str("[图片]");
                    if let Some(file) = seg["data"]["file"].as_str().and_then(record) {
                        images.push(file);
                    }
                }
                "record" => {
                    text.push_str("[语音]");
                    if let Some(file) = seg["data"]["file"].as_str().and_then(record) {
                        records.push(file);
                    }
                }
                "video" => text.push_str("[视频]"),
                _ => {}
            }
        }
    } else {
        let mut tail = value.as_str()?;
        while let Some((before, code)) = tail.split_once("[CQ:") {
            text.push_str(before);
            let (body, after) = code.split_once(']')?;
            let mut args = body.split(',');
            let kind = args.next();
            if kind == Some("at") {
                at |= args
                    .any(|arg| arg.strip_prefix("qq=").and_then(|n| n.parse().ok()) == Some(bot));
            } else if matches!(kind, Some("face")) {
                let face = args
                    .find_map(|arg| arg.strip_prefix("id="))
                    .unwrap_or_default();
                text.push_str(&incoming_face(face));
            } else if matches!(kind, Some("image")) {
                text.push_str("[图片]");
                if let Some(file) = args
                    .clone()
                    .find_map(|arg| arg.strip_prefix("file=").and_then(record))
                {
                    images.push(file);
                }
            } else if matches!(kind, Some("record")) {
                text.push_str("[语音]");
                if let Some(file) = args
                    .clone()
                    .find_map(|arg| arg.strip_prefix("file=").and_then(record))
                {
                    records.push(file);
                }
            } else if matches!(kind, Some("video")) {
                text.push_str("[视频]");
            }
            tail = after;
        }
        text.push_str(tail);
        // Decode only after tokenizing, so escaped CQ markup cannot authorize a group reply.
        text = text
            .replace("&#91;", "[")
            .replace("&#93;", "]")
            .replace("&amp;", "&");
    }
    Some((text, at, records, images))
}

const INVALID: &str = "语音引用无效或超过 12 MiB";
const MAX_AUDIO: usize = 12 * 1024 * 1024;

fn audio(dir: &Path, relative: &str, remaining: &mut usize) -> Result<String, &'static str> {
    let (folder, name) = relative.rsplit_once('/').ok_or(INVALID)?;
    let (stem, extension) = name.rsplit_once('.').ok_or(INVALID)?;
    if !matches!(folder, "media/tts/voice" | "plugins/tts/data/voice")
        || !matches!(extension, "wav" | "mp3" | "ogg")
        || stem.is_empty()
        || stem.len() > 128
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(INVALID);
    }
    // Windows canonical paths can be verbatim paths: append each component separately.
    let mut expected = dir.canonicalize().map_err(|_| INVALID)?;
    expected.extend(folder.split('/'));
    expected.push(name);
    if expected.canonicalize().map_err(|_| INVALID)? != expected || !expected.is_file() {
        return Err(INVALID);
    }
    let mut bytes = vec![];
    File::open(expected)
        .map_err(|_| INVALID)?
        .take(*remaining as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.is_empty() || bytes.len() > *remaining {
        return Err(INVALID);
    }
    *remaining -= bytes.len();
    let mut file = String::from("base64://");
    STANDARD.encode_string(bytes, &mut file);
    Ok(file)
}

#[derive(Clone)]
pub(crate) struct Reply {
    pub bot: u64,
    pub peer: Peer,
    pub text: String,
}

pub(crate) enum Format {
    Markup,
    Managed,
    Text,
    Voice(String),
}

pub(crate) struct Delivery {
    pub reply: Reply,
    pub format: Format,
    pub image_description: Option<String>,
}

impl Delivery {
    pub fn prepare(&self, dir: &Path) -> Result<(Value, Option<Reply>), &'static str> {
        match &self.format {
            Format::Markup => self.reply.prepare(dir),
            Format::Managed => {
                let mut segments = Vec::new();
                if let Some((body, id)) = trailing_sticker(&self.reply.text) {
                    use base64::Engine;
                    let bytes = bo_storage::chat::stickers::resolve(dir, id, |media| {
                        bo_capabilities::sticker_bytes(dir, media)
                    })
                    .ok_or("表情已移除或图片已变化，未发送")?;
                    if !body.is_empty() {
                        segments.push(json!({"type":"text","data":{"text":body}}));
                    }
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    segments
                        .push(json!({"type":"image","data":{"file":format!("base64://{data}")}}));
                    return Ok((self.reply.request(segments), None));
                }
                let (body, face) = trailing_face(&self.reply.text)
                    .map_or((self.reply.text.as_str(), None), |(body, id)| {
                        (body, Some(id))
                    });
                if !body.is_empty() {
                    segments.push(json!({"type":"text","data":{"text":body}}));
                }
                if let Some(id) = face {
                    segments.push(json!({"type":"face","data":{"id":id}}));
                }
                Ok((self.reply.request(segments), None))
            }
            Format::Text => {
                let segment = json!({"type":"text","data":{"text":self.reply.text}});
                Ok((self.reply.request(vec![segment]), None))
            }
            Format::Voice(id) => {
                if !id.starts_with("media/tts/voice/say-") {
                    return Err(INVALID);
                }
                let mut remaining = MAX_AUDIO;
                let file = audio(dir, id, &mut remaining)?;
                let mut segment = json!({"type":"record","data":{}});
                segment["data"]["file"] = Value::String(file);
                Ok((self.reply.request(vec![segment]), Some(self.reply.clone())))
            }
        }
    }
}

impl Reply {
    pub fn prepare(&self, dir: &Path) -> Result<(Value, Option<Self>), &'static str> {
        let mut segments = Vec::new();
        let mut plain = String::new();
        let mut remaining = MAX_AUDIO;
        let mut tail = self.text.as_str();
        loop {
            let voice = tail.find("[[voice:").map(|n| (n, "voice:"));
            let face = tail.find("[[face:").map(|n| (n, "face:"));
            let Some((at, kind)) = [voice, face].into_iter().flatten().min_by_key(|row| row.0)
            else {
                if !tail.is_empty() {
                    plain.push_str(tail);
                    segments.push(json!({"type":"text","data":{"text":tail}}));
                }
                break;
            };
            let before = &tail[..at];
            if !before.is_empty() {
                plain.push_str(before);
                segments.push(json!({"type":"text","data":{"text":before}}));
            }
            let marker = &tail[at + 2 + kind.len()..];
            let (value, after) = marker
                .split_once("]] ")
                .or_else(|| marker.split_once("]]"))
                .ok_or(INVALID)?;
            if segments.len() >= 32 {
                return Err("媒体段过多");
            }
            if kind == "voice:" {
                let file = audio(dir, value, &mut remaining)?;
                segments.push(json!({"type":"record","data":{"file":file}}));
            } else {
                if value.is_empty() || value.len() > 8 || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err("表情标记无效");
                }
                segments.push(json!({"type":"face","data":{"id":value}}));
                plain.push_str("[表情]");
            }
            tail = after;
        }
        let fallback = (remaining != MAX_AUDIO && !plain.trim().is_empty()).then_some(Self {
            text: plain,
            ..*self
        });
        Ok((self.request(segments), fallback))
    }

    fn request(&self, segments: Vec<Value>) -> Value {
        let mut request = match self.peer {
            Peer::Private(n) => json!({"action":"send_private_msg","params":{"user_id":n}}),
            Peer::Group(n) => json!({"action":"send_group_msg","params":{"group_id":n}}),
        };
        request["params"]["message"] = Value::Array(segments);
        request
    }
}
