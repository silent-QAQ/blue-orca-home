//! OneBot v11 forward and reverse WebSocket for an explicitly configured agent.
use super::*;
use futures_util::{SinkExt, StreamExt};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicI32, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::{
    Message,
    client::IntoClientRequest,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
    protocol::WebSocketConfig,
};

const SELF_ID: i32 = 10000;
const MAX_FRAME: usize = 256 * 1024;
static IDS: AtomicI32 = AtomicI32::new(10001);
static SERVERS: Mutex<Option<(PathBuf, Arc<Gateway>)>> = Mutex::new(None);
pub(crate) static MODE: RwLock<()> = RwLock::new(());

struct Gateway {
    endpoint: Endpoint,
    stop: watch::Sender<bool>,
    peer: Mutex<Option<mpsc::Sender<Value>>>,
    pending: Mutex<HashMap<i32, Pending>>,
}
enum Endpoint {
    Forward(u16),
    Reverse(reqwest::Url),
}

fn reverse_url(raw: &str) -> Result<reqwest::Url, String> {
    let invalid =
        "反向 OneBot 地址必须是无凭据、无查询参数的 wss:// 地址（本机可用 ws://127.0.0.1）";
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| invalid)?;
    if raw.len() > 2048
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "wss" || (url.scheme() == "ws" && url.host_str() == Some("127.0.0.1")))
    {
        return Err(invalid.into());
    }
    Ok(url)
}
struct Pending {
    context: Value,
    images: Vec<String>,
    progress: mpsc::Sender<String>,
    reply: oneshot::Sender<Result<String, String>>,
}
struct PendingGuard(Arc<Gateway>, i32, mpsc::Sender<Value>);
impl Drop for PendingGuard {
    fn drop(&mut self) {
        let removed = self
            .0
            .pending
            .lock()
            .is_ok_and(|mut pending| pending.remove(&self.1).is_some());
        if removed {
            let _ = self
                .2
                .try_send(json!({"post_type":"notice","notice_type":"bo.turn_closed",
                "time":now(),"self_id":SELF_ID,"message_id":self.1}));
        }
    }
}

pub fn interaction(dir: &Path) -> Result<bool, String> {
    match archive::settings(dir, &json!({}))?["runtime_mode"].as_str() {
        Some("kernel") => Ok(false),
        Some("interaction") => Ok(true),
        _ => Err("运行模式无效".into()),
    }
}

pub fn tunnel(dir: &Path, req: &Value) -> Reply {
    let path = profile(dir);
    let local_port = SERVERS
        .lock()
        .map_err(|_| "OneBot 网关状态不可用")?
        .as_ref()
        .filter(|(p, _)| *p == path)
        .and_then(|(_, g)| match &g.endpoint {
            Endpoint::Forward(port) => Some(*port),
            _ => None,
        })
        .ok_or("请先启动正向 OneBot 网关")?;
    tunnel_commands(local_port, req)
}

fn tunnel_commands(local_port: u16, req: &Value) -> Reply {
    let host = field(req, "host")?.trim();
    let user = field(req, "user")?.trim();
    if host.len() > 253
        || !host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || user.len() > 64
        || !user
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        || !user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err("请填写 SSH 用户名和服务器域名或 IPv4 地址".into());
    }
    let port = |key: &str, min: u64| {
        req[key]
            .as_u64()
            .filter(|n| (min..=65535).contains(n))
            .ok_or("请检查 SSH 端口和中转端口")
    };
    let ssh = port("ssh_port", 1)?;
    let relay = port("relay_port", 1024)?;
    let options =
        "-NT -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 -o ServerAliveCountMax=3";
    Ok(json!({
        "publish":format!("ssh {options} -p {ssh} -R 127.0.0.1:{relay}:127.0.0.1:{local_port} {user}@{host}"),
        "connect":format!("ssh {options} -p {ssh} -L 127.0.0.1:{local_port}:127.0.0.1:{relay} {user}@{host}"),
        "url":format!("ws://127.0.0.1:{local_port}/onebot/v11/ws"),
    }))
}

fn profile(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned())
}

pub fn shutdown(dir: &Path) {
    if let Ok(mut servers) = SERVERS.lock()
        && servers
            .as_ref()
            .is_some_and(|(path, _)| path == &profile(dir))
        && let Some((_, server)) = servers.take()
    {
        server.stop.send_replace(true);
    }
}

pub fn control(dir: &Path, req: &Value) -> Reply {
    let _mode = MODE.try_read().map_err(|_| "运行模式正在切换")?;
    if req["op"] == "interaction_stop" {
        shutdown(dir);
        return Ok(json!({"running":false}));
    }
    let path = profile(dir);
    let mut servers = SERVERS.lock().map_err(|_| "OneBot 网关状态不可用")?;
    if matches!(
        req["op"].as_str(),
        Some("interaction_start" | "interaction_reverse_start")
    ) {
        if !interaction(dir)? {
            return Err("请先切换到仅交互模式".into());
        }
        if servers.is_some() {
            return Err("OneBot 网关已启动，请先停止".into());
        }
        let endpoint = if req["op"] == "interaction_reverse_start" {
            Endpoint::Reverse(reverse_url(field(req, "url")?)?)
        } else {
            Endpoint::Forward(
                req["port"]
                    .as_u64()
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|v| *v >= 1024)
                    .ok_or("端口必须在 1024 至 65535 之间")?,
            )
        };
        let token = field(req, "token")?;
        if !(24..=128).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err("OneBot 令牌需为 24 至 128 位字母、数字、连字符或下划线".into());
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "无法启动 OneBot 网关")?;
        let listener = if let Endpoint::Forward(port) = &endpoint {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, *port))
                .map_err(|_| "无法监听 OneBot 端口")?;
            listener
                .set_nonblocking(true)
                .map_err(|_| "无法启动 OneBot 网关")?;
            let _enter = rt.enter();
            Some(tokio::net::TcpListener::from_std(listener).map_err(|_| "无法启动 OneBot 网关")?)
        } else {
            None
        };
        let stop = watch::channel(false).0;
        let gateway = Arc::new(Gateway {
            endpoint,
            stop,
            peer: Mutex::new(None),
            pending: Mutex::default(),
        });
        let worker = gateway.clone();
        let authorization = format!("Bearer {token}");
        let root = path.clone();
        std::thread::Builder::new()
            .name("orca-onebot-gateway".into())
            .spawn(move || {
                rt.block_on(async {
                    if let Some(listener) = listener {
                        serve(listener, worker, root, authorization).await;
                    } else {
                        dial(&worker, &root, &authorization).await;
                    }
                })
            })
            .map_err(|_| "无法启动 OneBot 网关")?;
        *servers = Some((path.clone(), gateway));
    }
    Ok(servers.as_ref().filter(|(dir, _)| dir == &path).map_or_else(
        || json!({"running":false,"connected":false}),
        |(_, g)| {
            let (transport, url) = match &g.endpoint {
                Endpoint::Forward(port) => ("forward", format!("ws://127.0.0.1:{port}/onebot/v11/ws")),
                Endpoint::Reverse(url) => ("reverse", url.to_string()),
            };
            json!({"running":true,"connected":g.peer.lock().is_ok_and(|p| p.is_some()),"transport":transport,"url":url})
        },
    ))
}

async fn serve(
    listener: tokio::net::TcpListener,
    gateway: Arc<Gateway>,
    root: PathBuf,
    authorization: String,
) {
    let mut stop = gateway.stop.subscribe();
    while !*stop.borrow() {
        let stream = tokio::select! {
            _ = stop.changed() => break,
            stream = listener.accept() => match stream { Ok((stream, _)) => stream, Err(_) => break },
        };
        let Ok(address) = listener.local_addr() else {
            break;
        };
        let port = address.port();
        let callback = |req: &Request, res: Response| {
            let host = format!("127.0.0.1:{port}");
            let tokens = req.headers().get_all("authorization");
            let mut tokens = tokens.iter();
            let authenticated = tokens
                .next()
                .is_some_and(|v| bool::from(v.as_bytes().ct_eq(authorization.as_bytes())))
                && tokens.next().is_none();
            if req
                .uri()
                .path_and_query()
                .is_some_and(|p| p.as_str() == "/onebot/v11/ws")
                && req
                    .headers()
                    .get("host")
                    .is_some_and(|v| v == host.as_str())
                && !req.headers().contains_key("origin")
                && authenticated
            {
                Ok(res)
            } else {
                let mut denied = ErrorResponse::new(None);
                *denied.status_mut() = StatusCode::UNAUTHORIZED;
                Err(denied)
            }
        };
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        let ws = tokio::select! {
            _ = stop.changed() => break,
            result = tokio::time::timeout(Duration::from_secs(4), tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(config))) => result,
        };
        let Ok(Ok(ws)) = ws else { continue };
        exchange(ws, &gateway, &root, &mut stop).await;
    }
}

async fn dial(gateway: &Gateway, root: &Path, authorization: &str) {
    let Endpoint::Reverse(url) = &gateway.endpoint else {
        return;
    };
    let Ok(auth) = authorization.parse::<tokio_tungstenite::tungstenite::http::HeaderValue>()
    else {
        return;
    };
    let mut stop = gateway.stop.subscribe();
    while !*stop.borrow_and_update() {
        let Ok(mut request) = url.as_str().into_client_request() else {
            return;
        };
        request.headers_mut().insert("authorization", auth.clone());
        request.headers_mut().insert(
            "x-self-id",
            SELF_ID.to_string().parse().expect("numeric ID"),
        );
        request
            .headers_mut()
            .insert("x-client-role", "Universal".parse().expect("static role"));
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        let connection = tokio::select! {
            _ = stop.changed() => break,
            result = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async_with_config(request, Some(config), false)) => result,
        };
        if let Ok(Ok((ws, _))) = connection {
            exchange(ws, gateway, root, &mut stop).await;
        }
        if *stop.borrow() {
            break;
        }
        tokio::select! {
            _ = stop.changed() => break,
            _ = tokio::time::sleep(Duration::from_secs(3)) => (),
        }
    }
}

async fn exchange<S>(
    mut ws: tokio_tungstenite::WebSocketStream<S>,
    gateway: &Gateway,
    root: &Path,
    stop: &mut watch::Receiver<bool>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    if *stop.borrow() {
        return;
    }
    let (tx, mut rx) = mpsc::channel::<Value>(16);
    *gateway.peer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
    let mut first = true;
    loop {
        let outgoing = tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = heartbeat.tick() => {
                let event = if first { json!({"meta_event_type":"lifecycle","sub_type":"connect"}) }
                    else { json!({"meta_event_type":"heartbeat","status":{"online":true,"good":true},"interval":15000}) };
                first = false;
                let mut event = event;
                event["post_type"] = json!("meta_event");
                event["self_id"] = json!(SELF_ID);
                event["time"] = json!(now());
                event
            },
            event = rx.recv() => match event { Some(event) => event, None => break },
            frame = ws.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str::<Value>(&text) {
                        Ok(req) => action(gateway, root, &req).await,
                        Err(_) => response(&Value::Null, Err((1400,"invalid JSON"))),
                    }
                },
                Some(Ok(Message::Ping(_))) => {
                    if !matches!(tokio::time::timeout(Duration::from_secs(3), ws.flush()).await, Ok(Ok(()))) { break; }
                    continue;
                },
                Some(Ok(Message::Pong(_))) => continue,
                _ => break,
            },
        };
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(3),
                ws.send(Message::Text(outgoing.to_string().into()))
            )
            .await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    gateway
        .peer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    gateway
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
type Action = Result<Value, (i32, &'static str)>;
fn response(echo: &Value, result: Action) -> Value {
    match result {
        Ok(data) => json!({"status":"ok","retcode":0,"data":data,"echo":echo}),
        Err((code, message)) => {
            json!({"status":"failed","retcode":code,"data":null,"message":message,"echo":echo})
        }
    }
}

fn numeric(value: &Value) -> Option<i32> {
    value
        .as_i64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| value.as_str()?.parse().ok())
}

fn reply_text(value: &Value) -> Option<String> {
    let text = if let Some(text) = value.as_str() {
        text.replace("&#91;", "[")
            .replace("&#93;", "]")
            .replace("&amp;", "&")
    } else {
        let mut text = String::new();
        for segment in value.as_array()? {
            match segment["type"].as_str()? {
                "text" => text.push_str(segment["data"]["text"].as_str()?),
                "reply" => (),
                _ => return None,
            }
        }
        text
    };
    (!text.trim().is_empty() && text.len() <= 64 * 1024 && !text.contains('\0')).then_some(text)
}

async fn action(g: &Gateway, dir: &Path, req: &Value) -> Value {
    let p = &req["params"];
    let result = match req["action"].as_str() {
        Some("get_login_info") => Ok(json!({"user_id":SELF_ID,"nickname":"Blue Orca Home"})),
        Some("get_status") => Ok(json!({"online":true,"good":true})),
        Some("get_version_info") => Ok(
            json!({"app_name":"Blue Orca Home","app_version":env!("CARGO_PKG_VERSION"),"protocol_version":"v11"}),
        ),
        Some("get_friend_list" | "get_group_list") => Ok(json!([])),
        Some("send_private_msg" | "send_msg")
            if p["message_type"].is_null() || p["message_type"] == "private" =>
        {
            match (numeric(&p["user_id"]), reply_text(&p["message"])) {
                (Some(id), Some(text)) => finish(g, id, Ok(text)),
                _ => Err((1400, "invalid private reply")),
            }
        }
        Some("bo.get_capabilities") => Ok(
            json!({"version":1,"actions":["bo.get_context","bo.get_attachment","bo.progress","bo.fail"]}),
        ),
        Some("bo.get_context") => active(g, p, |turn| Ok(turn.context.clone())),
        Some("bo.progress") => active(g, p, |turn| {
            let text = p["text"]
                .as_str()
                .filter(|v| v.len() <= 4096 && !v.contains('\0') && *v != "\u{1e}")
                .ok_or((1400, "invalid progress"))?;
            turn.progress
                .try_send(text.to_owned())
                .map_err(|_| (1408, "progress queue full"))?;
            Ok(json!({}))
        }),
        Some("bo.fail") => numeric(&p["message_id"])
            .ok_or((1400, "invalid message_id"))
            .and_then(|id| finish(g, id, Err("外部 OneBot Agent 未能完成本轮".into()))),
        Some("bo.get_attachment") => match active(g, p, |turn| {
            let index = p["index"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or((1400, "invalid attachment index"))?;
            turn.images
                .get(index)
                .cloned()
                .ok_or((1404, "attachment not found"))
        }) {
            Ok(id) => bo_capabilities::command(
                dir,
                &json!({"op":"media_open","id":id,"data":true}),
                None,
                "",
            )
            .await
            .map_err(|_| (1404, "attachment unavailable"))
            .and_then(|v| {
                if v["data"]
                    .as_str()
                    .is_some_and(|s| s.len() <= 12 * 1024 * 1024)
                {
                    Ok(json!({"mime":v["mime"],"data":v["data"]}))
                } else {
                    Err((1400, "attachment too large"))
                }
            }),
            Err(err) => Err(err),
        },
        _ => Err((1404, "unsupported action")),
    };
    response(&req["echo"], result)
}

fn active<T>(
    g: &Gateway,
    p: &Value,
    run: impl FnOnce(&Pending) -> Result<T, (i32, &'static str)>,
) -> Result<T, (i32, &'static str)> {
    let id = numeric(&p["message_id"]).ok_or((1400, "invalid message_id"))?;
    let pending = g
        .pending
        .lock()
        .map_err(|_| (1500, "gateway unavailable"))?;
    run(pending.get(&id).ok_or((1404, "turn is no longer active"))?)
}

fn finish(g: &Gateway, id: i32, reply: Result<String, String>) -> Action {
    let turn = g
        .pending
        .lock()
        .map_err(|_| (1500, "gateway unavailable"))?
        .remove(&id)
        .ok_or((1404, "turn is no longer active"))?;
    let reply_id = next_id().map_err(|_| (1500, "message IDs exhausted"))?;
    turn.reply
        .send(reply)
        .map_err(|_| (1404, "turn is no longer active"))?;
    Ok(json!({"message_id":reply_id}))
}

fn next_id() -> Result<i32, String> {
    let mut id = IDS.load(Ordering::Relaxed);
    loop {
        let next = id.checked_add(1).ok_or("OneBot 消息编号已用尽")?;
        match IDS.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(id),
            Err(current) => id = current,
        }
    }
}

pub async fn send(dir: &Path, req: &Value, delta: &Delta<'_>) -> Reply {
    relay(dir, req, delta, false).await
}
pub async fn send_channel(dir: &Path, req: &Value) -> Reply {
    relay(dir, req, &|_, _| {}, true).await
}

async fn relay(dir: &Path, req: &Value, delta: &Delta<'_>, channel: bool) -> Reply {
    let sid = field(req, "session_id")?;
    let id = field(req, "turn_id")?;
    let text = field(req, "text")?;
    let images: Vec<String> = if req["images"].is_null() {
        vec![]
    } else {
        serde_json::from_value(req["images"].clone()).map_err(|_| "图片参数无效")?
    };
    if images.len() > 16 || images.iter().any(|v| v.len() > 320 || v.contains('\0')) {
        return Err("图片参数无效".into());
    }
    let ticket = queue::register(dir, id, sid, text)?;
    let turn = &ticket.0;
    turn.disallow_append();
    if channel {
        channels::registered(dir, id)?;
    }
    turn.wait().await?;
    if !channel {
        archive::ensure_new(dir, sid, id)?;
    }
    let context = archive::interaction_context(dir, sid)?;
    let gateway = SERVERS
        .lock()
        .map_err(|_| "OneBot 网关状态不可用")?
        .as_ref()
        .filter(|(path, _)| path == &profile(dir))
        .map(|(_, g)| g.clone())
        .ok_or("请先在设置中启动 OneBot 网关")?;
    let peer = gateway
        .peer
        .lock()
        .map_err(|_| "OneBot 网关状态不可用")?
        .clone()
        .ok_or("OneBot 外部 Agent 尚未连接")?;
    let message_id = next_id()?;
    let (reply, mut received) = oneshot::channel();
    let (progress, mut updates) = mpsc::channel(8);
    let mut segments = vec![json!({"type":"text","data":{"text":text}})];
    for index in 0..images.len() {
        segments.push(json!({"type":"image","data":{"file":format!("orca:{message_id}:{index}")}}));
    }
    let avatar_actions: Vec<_> = req["avatar_actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| s.len() <= 80)
        .take(32)
        .collect();
    let details = json!({"session_id":sid,"channel":if channel {"qq"} else {"app"},
        "attachment_count":images.len(),"avatar_actions":avatar_actions});
    {
        let current = gateway.peer.lock().map_err(|_| "OneBot 网关状态不可用")?;
        if !current
            .as_ref()
            .is_some_and(|current| current.same_channel(&peer))
        {
            return Err("OneBot Agent 已断开连接".into());
        }
        gateway
            .pending
            .lock()
            .map_err(|_| "OneBot 网关状态不可用")?
            .insert(
                message_id,
                Pending {
                    context: details,
                    images: images.clone(),
                    progress,
                    reply,
                },
            );
    }
    let _pending = PendingGuard(gateway.clone(), message_id, peer.clone());
    let mut stop = gateway.stop.subscribe();
    if *stop.borrow_and_update() {
        return Err("OneBot 网关已停止".into());
    }
    peer.try_send(json!({"time":now(),"self_id":SELF_ID,"post_type":"message","message_type":"private",
        "sub_type":"friend","message_id":message_id,"user_id":message_id,"message":segments,
        "raw_message":cq_escape(text),"font":0,"sender":{"user_id":message_id,"nickname":"Blue Orca Home"}}))
        .map_err(|_| "OneBot 发送队列繁忙或连接已断开")?;
    let answer = turn.interruptible(async {
        tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                tokio::select! {
                    _ = stop.changed() => return Err("OneBot 网关已停止".into()),
                    Some(chunk) = updates.recv() => delta(&chunk, ""),
                    result = &mut received => return result.map_err(|_| "OneBot Agent 已断开连接".to_owned())?,
                }
            }
        }).await.map_err(|_| "OneBot Agent 回复超时")?
    }).await?;
    if !turn.seal()? {
        return Err("OneBot 本轮不能追加，请重新发送".into());
    }
    if !channel {
        let references = images
            .iter()
            .map(|id| format!("\n[[img:{id}]]"))
            .collect::<String>();
        chat::command(
            dir,
            &json!({"op":"commit","session_id":sid,"turn_id":id,"user":format!("{text}{references}"),
            "assistant":answer,"reasoning":"","has_image":!images.is_empty(),
            "persona_id":context["persona_id"],"persona_revision":context["persona_revision"]}),
        )?;
    }
    Ok(json!({"content":answer,"reasoning":"","tools":[]}))
}

fn cq_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::client::IntoClientRequest;

    #[test]
    fn reverse_requires_tls_outside_loopback_and_keeps_credentials_out_of_url() {
        for url in [
            "wss://agent.example.com:9271/onebot/v11/ws",
            "ws://127.0.0.1:9271/onebot/v11/ws",
        ] {
            assert!(reverse_url(url).is_ok(), "{url}");
        }
        for url in [
            "ws://agent.example.com/onebot/v11/ws",
            "wss://account:secret@agent.example.com/ws",
            "wss://agent.example.com/ws?token=secret",
            "https://agent.example.com/ws",
        ] {
            assert!(reverse_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn websocket_requires_token_and_relays_app_chat() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        bo_storage::initialize(root).unwrap();
        archive::settings(
            root,
            &json!({"op":"save_settings","runtime_mode":"interaction"}),
        )
        .unwrap();
        let sid = chat::command(
            root,
            &json!({"op":"put_session","title":"test","persona_id":"default","isolated":true}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let token = "local-test-token-123456789";
        let url = control(
            root,
            &json!({"op":"interaction_start","port":port,"token":token}),
        )
        .unwrap()["url"]
            .as_str()
            .unwrap()
            .to_owned();
        struct Stop<'a>(&'a Path);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                shutdown(self.0);
            }
        }
        let _stop = Stop(root);
        assert!(
            matches!(tungstenite::connect(url.as_str()), Err(tungstenite::Error::Http(r)) if r.status() == StatusCode::UNAUTHORIZED)
        );
        let mut handshake = url.into_client_request().unwrap();
        handshake
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut ws, _) = tungstenite::connect(handshake).unwrap();
        if let tungstenite::stream::MaybeTlsStream::Plain(stream) = ws.get_mut() {
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
        }
        let lifecycle: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(lifecycle["meta_event_type"], "lifecycle");
        std::thread::scope(|s| {
            let worker = s.spawn(|| {
                run(send(
                    root,
                    &json!({"session_id":sid,"turn_id":"test-turn","text":"hello"}),
                    &|_, _| {},
                ))
            });
            let event: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(event["message"][0]["data"]["text"], "hello");
            ws.send(Message::Text(json!({"action":"send_private_msg","params":{"user_id":event["user_id"],"message":"world"},"echo":17}).to_string().into())).unwrap();
            let ack: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(ack["retcode"], 0);
            assert_eq!(ack["echo"], 17);
            assert_eq!(worker.join().unwrap().unwrap()["content"], "world");
        });
        let history = chat::command(root, &json!({"op":"history","session_id":sid})).unwrap();
        assert_eq!(history[1]["text"], "world");
    }

    #[tokio::test]
    async fn pending_reply_is_delivered_once_and_extensions_are_turn_scoped() {
        let gateway = Gateway {
            endpoint: Endpoint::Forward(9271),
            stop: watch::channel(false).0,
            peer: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
        };
        let (reply, result) = oneshot::channel();
        let (progress, mut updates) = mpsc::channel(1);
        gateway.pending.lock().unwrap().insert(
            10001,
            Pending {
                context: json!({"session_id":"test"}),
                images: vec![],
                reply,
                progress,
            },
        );
        let root = Path::new(".");
        let r = action(
            &gateway,
            root,
            &json!({"action":"bo.get_context","params":{"message_id":10002}}),
        )
        .await;
        assert_eq!(r["retcode"], 1404);
        let r = action(&gateway, root, &json!({"action":"bo.progress","params":{"message_id":10001,"text":"working"},"echo":"p"})).await;
        assert_eq!(r["echo"], "p");
        assert_eq!(updates.recv().await.as_deref(), Some("working"));
        let reply = json!({"action":"send_private_msg","params":{"user_id":10001,"message":[{"type":"text","data":{"text":"done"}}]}});
        assert_eq!(action(&gateway, root, &reply).await["retcode"], 0);
        assert_eq!(result.await.unwrap().unwrap(), "done");
        assert_eq!(action(&gateway, root, &reply).await["retcode"], 1404);
    }
}
