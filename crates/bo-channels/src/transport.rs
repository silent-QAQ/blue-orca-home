use crate::{
    Handler,
    protocol::{Config, Delivery, Format, Incoming, Reply, id},
    service::{Shared, lock},
};
use bo_storage::chat::delivery as journal;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, path::PathBuf, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, accept_hdr_async_with_config, connect_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        handshake::server::{Request, Response},
        http::{HeaderValue, StatusCode, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Result<T> = std::result::Result<T, &'static str>;
const AUTH: &str = "鉴权失败，请检查令牌和路径";
const OFFLINE: &str = "连接中断，等待重连";
const TIMEOUT: &str = "等待协议端超时";
const STORE: &str = "投递记录读写失败，已暂停接收";
const WAIT: Duration = Duration::from_secs(15);

fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .max_message_size(Some(256 * 1024))
        .max_frame_size(Some(256 * 1024))
}

async fn connect(cfg: &Config, listener: Option<&TcpListener>) -> Result<Socket> {
    if let Some(listener) = listener {
        let (tcp, _) = listener.accept().await.map_err(|_| OFFLINE)?;
        #[allow(clippy::result_large_err)]
        let verify = |request: &Request, response: Response| {
            let auth = request
                .headers()
                .get(AUTHORIZATION)
                .map(HeaderValue::as_bytes)
                .unwrap_or_default();
            if request.uri().path() != "/ws"
                || request.uri().query().is_some()
                || !bool::from(auth.ct_eq(cfg.bearer.as_bytes()))
            {
                let mut denied = tokio_tungstenite::tungstenite::http::Response::new(None);
                *denied.status_mut() = StatusCode::UNAUTHORIZED;
                return Err(denied);
            }
            Ok(response)
        };
        return timeout(
            WAIT,
            accept_hdr_async_with_config(MaybeTlsStream::Plain(tcp), verify, Some(limits())),
        )
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|_| AUTH);
    }
    let mut request = cfg
        .url
        .as_deref()
        .ok_or(OFFLINE)?
        .into_client_request()
        .map_err(|_| OFFLINE)?;
    let mut token = HeaderValue::from_str(&cfg.bearer).map_err(|_| AUTH)?;
    token.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, token);
    timeout(
        WAIT,
        connect_async_with_config(request, Some(limits()), false),
    )
    .await
    .map_err(|_| TIMEOUT)?
    .map(|(socket, _)| socket)
    .map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(r)
            if matches!(r.status().as_u16(), 401 | 403) =>
        {
            AUTH
        }
        _ => OFFLINE,
    })
}

struct Link<'a> {
    socket: Socket,
    cfg: &'a Config,
    state: &'a Shared,
    queue: VecDeque<Incoming>,
    sequence: u64,
    bot: u64,
}

impl Link<'_> {
    // This service has its own worker thread. Complete the short transaction
    // before publishing a result or allowing stop/restart to take ownership.
    fn finish(
        &self,
        dir: &std::path::Path,
        id: u64,
        status: &'static str,
        reason: &'static str,
        reply: Option<Delivery>,
    ) -> Result<()> {
        let voice = reply.as_ref().and_then(|d| match &d.format {
            Format::Voice(id) => Some(id.as_str()),
            _ => None,
        });
        let retry = journal::finish(
            dir,
            id,
            status,
            reason,
            reply.as_ref().map(|d| d.reply.text.as_str()),
            voice,
        )
        .map_err(|_| STORE)?;
        lock(self.state).update(id, status, reason, reply.filter(|_| retry));
        Ok(())
    }

    async fn read(&mut self) -> Result<Option<Value>> {
        let frame = match self.socket.next().await {
            Some(Ok(Message::Text(s))) => s,
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Err(OFFLINE),
            Some(Ok(_)) => return Ok(None),
        };
        let Ok(value) = serde_json::from_str::<Value>(&frame) else {
            return Ok(None);
        };
        if let Some(event) = self.cfg.incoming(self.bot, &value) {
            if self.queue.len() < 16 {
                self.queue.push_back(event);
            } else {
                lock(self.state).error = "接收队列已满，已忽略新消息";
            }
        } else if value.get("post_type").is_none() && value.get("echo").is_some() {
            return Ok(Some(value));
        }
        Ok(None)
    }

    async fn rpc(&mut self, mut request: Value) -> Result<Value> {
        self.sequence += 1;
        let echo = format!("bo-{}", self.sequence);
        request["echo"] = Value::String(echo.clone());
        timeout(WAIT, async {
            self.socket
                .send(Message::text(request.to_string()))
                .await
                .map_err(|_| OFFLINE)?;
            loop {
                if let Some(v) = self.read().await?
                    && v["echo"] == echo
                {
                    return Ok(v);
                }
            }
        })
        .await
        .map_err(|_| TIMEOUT)?
    }

    async fn login(&mut self) -> Result<()> {
        let info = self
            .rpc(json!({"action":"get_login_info","params":{}}))
            .await?;
        if info["status"] != "ok" || info["retcode"] != 0 {
            return Err(AUTH);
        }
        self.bot = id(&info["data"]["user_id"]).ok_or("机器人身份无效")?;
        let mut state = lock(self.state);
        state.bot = Some(self.bot);
        state.error = "";
        Ok(())
    }

    async fn deliver(
        &mut self,
        dir: &std::path::Path,
        delivery: u64,
        mut reply: Delivery,
    ) -> Result<()> {
        let mut downgraded = false;
        loop {
            let prepared = if matches!(&reply.format, Format::Voice(_)) {
                let root = dir.to_owned();
                let job = tokio::task::spawn_blocking(move || {
                    let prepared = reply.prepare(&root);
                    (reply, prepared)
                });
                let Ok((original, result)) = job.await else {
                    return self.finish(dir, delivery, "delivery_failure", "语音读取失败", None);
                };
                reply = original;
                result
            } else {
                reply.prepare(dir)
            };
            let (request, fallback) = match prepared {
                Ok(value) => value,
                Err(reason) => {
                    return self.finish(dir, delivery, "delivery_failure", reason, None);
                }
            };
            if !journal::sending(dir, delivery, downgraded).map_err(|_| STORE)? {
                return self.finish(
                    dir,
                    delivery,
                    "delivery_failure",
                    "会话、人格或保留规则已变更，已取消投递",
                    None,
                );
            }
            let result = match self.rpc(request).await {
                Ok(result) => result,
                Err(reason) => {
                    self.finish(
                        dir,
                        delivery,
                        "uncertain",
                        "未获得回执，请核实送达情况",
                        None,
                    )?;
                    return Err(reason);
                }
            };
            if result["status"] == "ok" && result["retcode"] == 0 {
                self.finish(
                    dir,
                    delivery,
                    "sent",
                    if downgraded {
                        "语音被拒，已送达文字"
                    } else {
                        "已送达"
                    },
                    Some(reply),
                )?;
            } else if result["status"] == "failed"
                && result["retcode"]
                    .as_i64()
                    .is_some_and(|code| code != 0 && code != 1)
                && !uncertain_response(&result)
            {
                if let Some(text) = fallback.filter(|_| voice_rejected(&result)) {
                    downgraded = true;
                    reply = Delivery {
                        reply: text,
                        format: Format::Text,
                    };
                    continue;
                }
                self.finish(
                    dir,
                    delivery,
                    "delivery_failure",
                    "协议端明确拒绝投递",
                    Some(reply),
                )?;
            } else {
                self.finish(
                    dir,
                    delivery,
                    "uncertain",
                    "协议端未确认送达，不自动重发",
                    None,
                )?;
            }
            return Ok(());
        }
    }

    async fn session(
        &mut self,
        root: &std::path::Path,
        db: &Connection,
        handler: &Arc<Handler>,
        retry: &mut mpsc::Receiver<u64>,
    ) -> Result<()> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                let digest = Sha256::digest(format!("{}:{}", event.source, event.message_id));
                // Pre-v7 deduplication keys stay readable. All new keys are
                // committed atomically with the inbound row in the main DB.
                if db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM seen WHERE digest=?)",
                        [&digest[..]],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(|_| STORE)?
                {
                    continue;
                }
                let managed = lock(self.state).managed;
                let Some((delivery, turn, cacheable)) = journal::receive(
                    root,
                    journal::Incoming {
                        source: &event.source,
                        sender: event.sender,
                        external_id: event.message_id,
                        digest: &digest,
                        text: &event.text,
                        managed,
                    },
                )
                .map_err(|_| STORE)?
                else {
                    continue;
                };
                lock(self.state).reserve(delivery);
                let dir = root.to_owned();
                let model = handler.clone();
                let mut job = tokio::task::spawn_blocking(move || {
                    model(
                        &dir,
                        &event.source,
                        &event.text,
                        event.sender,
                        &turn,
                        cacheable,
                    )
                });
                let mut interrupted = false;
                let outcome = loop {
                    tokio::select! {
                        value = &mut job => break value,
                        frame = self.read(), if !interrupted => if frame.is_err() {
                            interrupted = true;
                            let mut state = lock(self.state);
                            state.bot = None;
                            state.error = OFFLINE;
                        }
                    }
                };
                match outcome {
                    Ok(Ok((text, format))) if !text.trim().is_empty() && text.len() <= 65536 => {
                        let reply = Delivery {
                            reply: Reply {
                                bot: self.bot,
                                peer: event.peer,
                                text,
                            },
                            format,
                        };
                        if interrupted {
                            self.finish(
                                root,
                                delivery,
                                "delivery_failure",
                                "发送前已断开",
                                Some(reply),
                            )?;
                        } else {
                            lock(self.state).update(delivery, "pending", "正在发送", None);
                            self.deliver(root, delivery, reply).await?;
                        }
                    }
                    Ok(Err(reason)) => {
                        self.finish(root, delivery, "generated_failure", reason, None)?
                    }
                    _ => self.finish(
                        root,
                        delivery,
                        "generated_failure",
                        crate::GENERATION_FAILED,
                        None,
                    )?,
                }
                if interrupted {
                    return Err(OFFLINE);
                }
                continue;
            }
            tokio::select! {
                Some(delivery) = retry.recv() => {
                    let reply = lock(self.state).start_retry(delivery, self.bot);
                    if let Some(reply) = reply { self.deliver(root, delivery, reply).await?; }
                }
                frame = timeout(Duration::from_secs(45), self.read()) => match frame {
                    Ok(frame) => { frame?; }
                    Err(_) => {
                        timeout(WAIT, self.socket.send(Message::Ping(Default::default()))).await.map_err(|_| TIMEOUT)?.map_err(|_| OFFLINE)?;
                        timeout(WAIT, self.read()).await.map_err(|_| TIMEOUT)??;
                    }
                }
            }
        }
    }
}

// Only a definite protocol refusal may become delivery_failure (and be retried).
// Ambiguous responses stay uncertain so a delivery is never blindly resent.
fn uncertain_response(response: &Value) -> bool {
    let wording = ["wording", "message", "msg"]
        .iter()
        .filter_map(|&key| response[key].as_str())
        .collect::<String>()
        .to_ascii_lowercase();
    [
        "unknown",
        "uncertain",
        "timeout",
        "timed out",
        "try again",
        "temporary",
        "未知",
        "不确定",
        "超时",
        "稍后",
        "重试",
        "繁忙",
        "异常",
    ]
    .iter()
    .any(|term| wording.contains(term))
        || matches!(response["retcode"].as_i64(), Some(-1 | -999 | 10001))
}

fn voice_rejected(response: &Value) -> bool {
    ["wording", "message", "msg"]
        .iter()
        .filter_map(|&key| response[key].as_str())
        .any(|reason| {
            let reason = reason.to_ascii_lowercase();
            ["record", "voice", "audio", "语音", "音频"]
                .iter()
                .any(|s| reason.contains(s))
                && [
                    "unsupported",
                    "not supported",
                    "reject",
                    "denied",
                    "不支持",
                    "拒绝",
                    "禁止",
                ]
                .iter()
                .any(|s| reason.contains(s))
        })
}

pub(crate) async fn serve(
    root: PathBuf,
    cfg: Config,
    handler: Arc<Handler>,
    state: Shared,
    mut retry: mpsc::Receiver<u64>,
) -> &'static str {
    let Ok(db) = Connection::open(root.join("onebot-seen.sqlite3")) else {
        return STORE;
    };
    if db.busy_timeout(Duration::from_millis(100)).is_err()
        || db
            .execute_batch("CREATE TABLE IF NOT EXISTS seen(digest BLOB NOT NULL UNIQUE)")
            .is_err()
    {
        return STORE;
    }
    let listener = if cfg.url.is_none() {
        match TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, cfg.port)).await {
            Ok(socket) => Some(socket),
            Err(_) => return "本机监听失败，请检查端口占用",
        }
    } else {
        None
    };
    let mut delay = 1;
    loop {
        let error = match connect(&cfg, listener.as_ref()).await {
            Ok(socket) => {
                let mut link = Link {
                    socket,
                    cfg: &cfg,
                    state: &state,
                    sequence: 0,
                    queue: VecDeque::new(),
                    bot: 0,
                };
                match link.login().await {
                    Err(e) => e,
                    Ok(()) => {
                        delay = 1;
                        link.session(&root, &db, &handler, &mut retry)
                            .await
                            .err()
                            .unwrap_or(OFFLINE)
                    }
                }
            }
            Err(e) => e,
        };
        {
            let mut s = lock(&state);
            s.bot = None;
            s.error = error;
        }
        if error == STORE {
            return STORE;
        }
        if listener.is_none() {
            sleep(Duration::from_secs(delay)).await;
            delay = (delay * 2).min(30);
        }
    }
}
