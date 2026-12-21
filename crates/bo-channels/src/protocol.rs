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
        let (text, mentioned) = decode_message(&v["message"], bot)?;
        let text = text.trim();
        if (matches!(peer, Peer::Group(_)) && !mentioned) || text.is_empty() || text.len() > 32768 {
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
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Peer {
    Private(u64),
    Group(u64),
}

pub(crate) struct Incoming {
    pub sender: u64,
    pub peer: Peer,
    pub source: String,
    pub message_id: i64,
    pub text: String,
}

fn decode_message(value: &Value, bot: u64) -> Option<(String, bool)> {
    let mut text = String::new();
    let mut at = false;
    if let Some(parts) = value.as_array() {
        for seg in parts {
            match seg["type"].as_str()? {
                "text" => text.push_str(seg["data"]["text"].as_str()?),
                "at" => at |= id(&seg["data"]["qq"]) == Some(bot),
                _ => {}
            }
        }
    } else {
        let mut tail = value.as_str()?;
        while let Some((before, code)) = tail.split_once("[CQ:") {
            text.push_str(before);
            let (body, after) = code.split_once(']')?;
            let mut args = body.split(',');
            if args.next() == Some("at") {
                at |= args
                    .any(|arg| arg.strip_prefix("qq=").and_then(|n| n.parse().ok()) == Some(bot));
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
    Some((text, at))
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
    Text,
    Voice(String),
}

pub(crate) struct Delivery {
    pub reply: Reply,
    pub format: Format,
}

impl Delivery {
    pub fn prepare(&self, dir: &Path) -> Result<(Value, Option<Reply>), &'static str> {
        match &self.format {
            Format::Markup => self.reply.prepare(dir),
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
        while let Some((before, marker)) = tail.split_once("[[voice:") {
            let (path, after) = marker.split_once("]]").ok_or(INVALID)?;
            if segments.len() >= 32 {
                return Err("语音段过多");
            }
            if !before.is_empty() {
                plain.push_str(before);
                segments.push(json!({"type":"text","data":{"text":before}}));
            }
            let file = audio(dir, path, &mut remaining)?;
            segments.push(json!({"type":"record","data":{"file":file}}));
            tail = after;
        }
        if !tail.is_empty() {
            plain.push_str(tail);
            segments.push(json!({"type":"text","data":{"text":tail}}));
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
