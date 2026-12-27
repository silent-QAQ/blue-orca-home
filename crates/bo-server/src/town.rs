use super::*;
use futures_util::SinkExt;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

const MAX: usize = 4 * 1024 * 1024;

pub(super) fn is_upload(req: &Request) -> bool {
    req.method() == Method::POST
        && matches!(
            req.uri().path(),
            "/api/town/files/avatar" | "/api/town/files/attachment"
        )
}

pub(super) async fn file(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    req: Request,
) -> ApiResult {
    let _slot = app
        .tasks
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let data = if is_upload(&req) {
        let bytes = timeout(
            Duration::from_secs(15),
            axum::body::to_bytes(req.into_body(), MAX),
        )
        .await
        .map_err(|_| error(StatusCode::REQUEST_TIMEOUT, "读取文件超时"))?
        .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "文件不能超过 4 MiB"))?;
        if bytes.is_empty() {
            return Err(invalid("文件不能为空"));
        }
        bytes
    } else if req.method() == Method::GET
        && id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        Bytes::new()
    } else {
        return Err(invalid("小镇文件路径无效"));
    };
    let input = TownProxyInput {
        op: "request".into(),
        path: Some(format!("/api/v1/files/{id}")),
        base: None,
        email: None,
        password: None,
        payload: None,
    };
    town_proxy_inner(app, login, input, Some(data)).await
}

pub(super) async fn download(mut response: reqwest::Response) -> ApiResult {
    let mime = match response.headers().get(header::CONTENT_TYPE) {
        Some(v) if v == "image/png" => "image/png",
        _ => "application/octet-stream",
    };
    let mut bytes = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|_| error(StatusCode::BAD_GATEWAY, "下载中断"))?
    {
        if bytes.len() + part.len() > MAX {
            return Err(error(StatusCode::BAD_GATEWAY, "小镇文件过大"));
        }
        bytes.extend_from_slice(&part);
    }
    Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response())
}

pub(super) async fn live(login: Arc<Login>) -> ApiResult {
    let permit = login
        .town_streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let town = login
        .town
        .lock()
        .map_err(|_| invalid(BUSY))?
        .clone()
        .ok_or_else(|| invalid("请先登录小镇"))?;
    let mut url = town_base(&town.base).map_err(invalid)?;
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| invalid("小镇地址无效"))?;
    url.set_path("/api/v1/live");
    let config = WebSocketConfig::default()
        .max_frame_size(Some(512))
        .max_message_size(Some(512));
    let handshake = async {
        let (mut socket, _) =
            tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), false)
                .await
                .map_err(|e| e.to_string())?;
        socket
            .send(Message::Text(town.access_token.clone().into()))
            .await
            .map_err(|e| e.to_string())?;
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) if text == "ready" => return Ok(socket),
                Some(Ok(Message::Ping(data))) => socket
                    .send(Message::Pong(data))
                    .await
                    .map_err(|e| e.to_string())?,
                Some(Ok(Message::Pong(_))) => {}
                _ => return Err("游戏实时通道未完成认证".to_owned()),
            }
        }
    };
    let mut socket = timeout(Duration::from_secs(12), handshake)
        .await
        .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, "连接游戏实时通道超时"))?
        .map_err(|_| error(StatusCode::BAD_GATEWAY, "无法连接游戏实时通道"))?;
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(1);
    tokio::spawn(async move {
        let _permit = permit;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last = Instant::now();
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                _ = tick.tick() => {
                    if last.elapsed() > Duration::from_secs(45)
                        || login.revoked.load(Ordering::Acquire)
                        || !login.town.lock().is_ok_and(|t| t.as_ref().is_some_and(|s| s.access_token == town.access_token)) {
                        break;
                    }
                },
                message = socket.next() => {
                    last = Instant::now();
                    match message {
                        Some(Ok(Message::Text(text))) if matches!(text.as_str(), "ready" | "refresh") => {
                            // One pending hint covers all changes until the next authenticated read.
                            let _ = tx.try_send(Ok(Bytes::from_static(b"\n")));
                        }
                        Some(Ok(Message::Ping(data))) => {
                            if socket.send(Message::Pong(data)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Pong(_))) => {}
                        _ => break,
                    }
                }
            }
        }
    });
    Ok(Body::from_stream(ReceiverStream::new(rx)).into_response())
}
