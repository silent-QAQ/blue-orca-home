use crate::{
    command,
    protocol::{Config, Peer, Reply},
    set_handler,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    accept_hdr_async, connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        handshake::server::{Request, Response},
    },
};

fn start() -> Value {
    json!({"op":"channel_start","mode":"reverse","listenPort":6199,"accessToken":"synthetic-guard","allowedUsers":["2"], "replyGroups":true,"groupAllowList":[3]})
}

fn event(n: i64) -> Value {
    json!({"post_type":"message","self_id":1,"message_id":n,"message_type":"private","user_id":2,"message":"test"})
}

#[test]
fn allow_lists_and_at_are_enforced_for_both_encodings() {
    let mut request = start();
    let cfg = Config::parse(&request).unwrap();
    let mut e = event(-1);
    assert_eq!(cfg.incoming(1, &e).unwrap().source, "onebot:1:private:2");
    assert!(cfg.incoming(3, &e).is_none());
    e["user_id"] = json!(4);
    assert!(cfg.incoming(1, &e).is_none());
    e["message_type"] = json!("group");
    e["group_id"] = json!(3);
    for text in ["test", "[CQ:at,qq=11]test", "&#91;CQ:at,qq=1&#93;test"] {
        e["message"] = json!(text);
        assert!(!cfg.incoming(1, &e).unwrap().mentioned);
    }
    e["message"] = json!("[CQ:at,qq=1] hello &amp; &#91;x&#93;");
    assert_eq!(cfg.incoming(1, &e).unwrap().text, "hello & [x]");
    e["message"] = json!([{"type":"at","data":{"qq":"1"}},{"type":"text","data":{"text":"ok"}}]);
    assert_eq!(cfg.incoming(1, &e).unwrap().source, "onebot:1:group:3");
    request["replyGroups"] = json!(false);
    assert!(Config::parse(&request).unwrap().incoming(1, &e).is_none());
    e["user_id"] = json!(1);
    assert!(cfg.incoming(1, &e).is_none());
    e["user_id"] = json!(2);
    e["group_id"] = json!(5);
    assert!(cfg.incoming(1, &e).is_none());
}

#[test]
fn configured_group_names_only_match_direct_address() {
    let mut request = start();
    request["groupMentionNames"] = json!(["大肥鱼", "蓝鲸"]);
    let cfg = Config::parse(&request).unwrap();
    let mut e = event(1);
    e["message_type"] = json!("group");
    e["group_id"] = json!(3);
    for (message, called) in [
        (json!("大肥鱼，帮我看看"), true),
        (json!("蓝鲸"), true),
        (
            json!([{"type":"text","data":{"text":"大肥鱼：在吗"}}]),
            true,
        ),
        (json!("大肥鱼今天说了什么"), false),
        (json!("我刚看见大肥鱼"), false),
        (json!("蓝鲸鱼，帮我看看"), false),
    ] {
        e["message"] = message;
        assert_eq!(cfg.incoming(1, &e).unwrap().mentioned, called);
    }
    e["message"] = json!("大肥鱼，帮我看看");
    assert!(
        !Config::parse(&start())
            .unwrap()
            .incoming(1, &e)
            .unwrap()
            .mentioned
    );
    e["group_id"] = json!(5);
    assert!(cfg.incoming(1, &e).is_none());
    request["groupMentionNames"] = json!(["鱼"]);
    assert!(Config::parse(&request).is_err());
}

#[test]
fn media_segments_are_preserved_as_safe_chat_markers() {
    let cfg = Config::parse(&start()).unwrap();
    let mut e = event(99);
    e["message_type"] = json!("group");
    e["group_id"] = json!(3);
    e["message"] = json!([
        {"type":"face","data":{"id":"14"}},
        {"type":"image","data":{"file":"/private/path"}},
        {"type":"record","data":{"file":"/private/audio"}},
        {"type":"text","data":{"text":"请解释"}}
    ]);
    let incoming = cfg.incoming(1, &e).unwrap();
    assert_eq!(incoming.text, "[QQ表情：微笑][图片][语音]请解释");
    e["message"] = json!("[CQ:face,id=76]");
    assert_eq!(cfg.incoming(1, &e).unwrap().text, "[QQ表情：赞]");
    assert_eq!(incoming.records, vec!["/private/audio"]);
    assert_eq!(incoming.images, vec!["/private/path"]);
    assert!(!incoming.mentioned);
}

#[test]
fn config_denies_implicit_start_and_inline_credentials() {
    assert!(Config::parse(&json!({})).is_err());
    let mut req = start();
    req["mode"] = json!("forward");
    for url in [
        "ws://example.org",
        "wss://user:password@example.org",
        "ws://127.0.0.1/?key=a",
        "http://localhost",
    ] {
        req["wsUrl"] = json!(url);
        assert!(Config::parse(&req).is_err());
    }
    req["wsUrl"] = json!("wss://example.org/ws");
    assert!(Config::parse(&req).is_ok());
    req["accessToken"] = json!("invalid\r\nvalue");
    assert!(Config::parse(&req).is_err());
}

#[test]
fn audio_cannot_read_other_paths() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("media/tts/voice");
    fs::create_dir_all(&folder).unwrap();
    fs::write(root.path().join("secret.wav"), b"no").unwrap();
    fs::File::create(folder.join("large.wav"))
        .unwrap()
        .set_len(12 * 1024 * 1024 + 1)
        .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.path().join("secret.wav"), folder.join("link.wav")).unwrap();
    for file in [
        "../../../secret.wav",
        "link.wav",
        "large.wav",
        "bad.exe",
        "C:\\a.mp3",
    ] {
        let reply = Reply {
            bot: 1,
            peer: Peer::Group(3),
            text: format!("[[voice:media/tts/voice/{file}]]"),
        };
        assert!(reply.prepare(root.path()).is_err());
    }
}

#[test]
fn managed_faces_never_enable_file_markers() {
    use crate::protocol::{Delivery, Format};
    let body = "[[voice:media/tts/voice/a.wav]] [[face:999]]";
    let delivery = Delivery {
        reply: Reply {
            bot: 1,
            peer: Peer::Private(2),
            text: format!("{body} [[face:14]]"),
        },
        format: Format::Managed,
        image_description: None,
    };
    let (request, _) = delivery.prepare(Path::new(".")).unwrap();
    assert_eq!(
        request["params"]["message"],
        json!([
            {"type":"text","data":{"text":body}},
            {"type":"face","data":{"id":"14"}}
        ])
    );
    assert!(crate::protocol::trailing_face(body).is_none());
}

#[test]
fn face_marker_becomes_a_face_segment() {
    let root = tempfile::tempdir().unwrap();
    let reply = Reply {
        bot: 1,
        peer: Peer::Private(2),
        text: "你好 [[face:14]]".into(),
    };
    let (request, fallback) = reply.prepare(root.path()).unwrap();
    assert!(fallback.is_none());
    assert_eq!(
        request["params"]["message"][1],
        json!({
            "type":"face", "data":{"id":"14"}
        })
    );
    let invalid = Reply {
        text: "[[face:x]]".into(),
        ..reply
    };
    assert!(invalid.prepare(root.path()).is_err());
}

fn status(dir: &Path) -> Value {
    let snapshot = command(dir, &json!({"op":"channel_status"})).unwrap();
    assert!(!snapshot.to_string().contains("synthetic-guard"));
    snapshot
}

async fn wait_until(dir: &Path, predicate: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(4), async {
        loop {
            let s = status(dir);
            if predicate(&s) {
                return s;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

async fn next<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
) -> Value {
    let text = socket.next().await.unwrap().unwrap().into_text().unwrap();
    serde_json::from_str(&text).unwrap()
}

fn frame(v: Value) -> Message {
    Message::text(v.to_string())
}

#[tokio::test]
async fn loopback_login_reconnect_dedup_retry_and_voice_receipts() {
    timeout(Duration::from_secs(30), loopback()).await.unwrap();
    timeout(Duration::from_secs(20), managed_restart())
        .await
        .unwrap();
}

async fn managed_restart() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut req = start();
    req["mode"] = json!("forward");
    req["wsUrl"] = json!(format!("ws://{}", server.local_addr().unwrap()));
    let calls = Arc::new(AtomicUsize::new(0));
    let history = || {
        bo_storage::chat::command(
            dir,
            &json!({"op":"history","session_id":"onebot:1:private:2"}),
        )
        .unwrap()
    };
    for phase in 0..3 {
        let count = calls.clone();
        crate::start_managed_session(
            dir,
            &req,
            move |_, _, _, _, _| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok("只生成一次".into())
            },
            |_, _| unreachable!(),
        )
        .unwrap();
        let (stream, _) = server.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let login = next(&mut ws).await;
        ws.send(frame(
            json!({"echo":login["echo"],"status":"ok","retcode":0,"data":{"user_id":1}}),
        ))
        .await
        .unwrap();
        wait_until(dir, |v| v["connected"] == true).await;
        ws.send(frame(event(101))).await.unwrap();
        if phase == 0 {
            let send = next(&mut ws).await;
            assert_eq!(history().as_array().unwrap().len(), 1);
            ws.send(frame(
                json!({"echo":send["echo"],"status":"failed","retcode":400}),
            ))
            .await
            .unwrap();
            wait_until(dir, |v| v["receipts"][0]["retryable"] == true).await;
        } else if phase == 1 {
            assert_eq!(history().as_array().unwrap().len(), 1);
            assert!(
                timeout(Duration::from_millis(150), ws.next())
                    .await
                    .is_err()
            );
            command(dir, &json!({"op":"channel_retry","deliveryId":1})).unwrap();
            let send = next(&mut ws).await;
            assert_eq!(send["params"]["message"][0]["data"]["text"], "只生成一次");
            ws.send(frame(
                json!({"echo":send["echo"],"status":"ok","retcode":0}),
            ))
            .await
            .unwrap();
            wait_until(dir, |v| v["receipts"][0]["status"] == "sent").await;
            assert_eq!(history()[1]["text"], "只生成一次");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            ws.send(frame(event(102))).await.unwrap();
            let _ = next(&mut ws).await;
            drop(ws);
            wait_until(dir, |v| v["receipts"][0]["status"] == "uncertain").await;
        } else {
            assert_eq!(status(dir)["receipts"][0]["status"], "uncertain");
            assert!(command(dir, &json!({"op":"channel_retry","deliveryId":2})).is_err());
            assert_eq!(history().as_array().unwrap().len(), 3);
            assert_eq!(calls.load(Ordering::SeqCst), 2);
        }
        command(dir, &json!({"op":"channel_stop"})).unwrap();
    }
}

async fn loopback() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert_eq!(status(dir)["running"], false);
    assert!(!dir.join("onebot-seen.sqlite3").exists());
    fs::create_dir_all(dir.join("media/tts/voice")).unwrap();
    fs::write(dir.join("media/tts/voice/a.wav"), b"abc").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    set_handler(move |_, source, text| {
        if source == "onebot:1:group:3" {
            return Ok(text.to_string());
        }
        assert_eq!(source, "onebot:1:private:2");
        assert_eq!(text, "test");
        count.fetch_add(1, Ordering::SeqCst);
        Ok("前[[voice:media/tts/voice/a.wav]]后".into())
    });
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut request = start();
    request["mode"] = json!("forward");
    request["wsUrl"] = json!(format!("ws://{}", server.local_addr().unwrap()));
    command(dir, &request).unwrap();
    assert!(command(dir, &request).is_err());
    for attempt in 0..2 {
        let (stream, _) = server.accept().await.unwrap();
        #[allow(clippy::result_large_err)]
        let auth = |req: &Request, resp: Response| {
            assert_eq!(req.headers()["authorization"], "Bearer synthetic-guard");
            Ok(resp)
        };
        let mut ws = accept_hdr_async(stream, auth).await.unwrap();
        let login = next(&mut ws).await;
        assert_eq!(login["action"], "get_login_info");
        ws.send(frame(
            json!({"echo":login["echo"],"status":"ok","retcode":0,"data":{"user_id":1}}),
        ))
        .await
        .unwrap();
        wait_until(dir, |s| s["botId"] == "1").await;
        if attempt == 0 {
            continue;
        }
        for _ in 0..2 {
            ws.send(frame(event(1))).await.unwrap();
        }
        let send = next(&mut ws).await;
        let parts = &send["params"]["message"];
        assert_eq!(send["action"], "send_private_msg");
        assert_eq!(parts[0]["data"]["text"], "前");
        assert_eq!(parts[1]["data"]["file"], "base64://YWJj");
        assert_eq!(parts[2]["data"]["text"], "后");
        ws.send(frame(json!({"echo":"unrelated","status":"ok","retcode":0})))
            .await
            .unwrap();
        ws.send(frame(json!({"echo":send["echo"],"status":"failed","retcode":400,"wording":"record unsupported"}))).await.unwrap();
        let fallback = next(&mut ws).await;
        assert_eq!(
            fallback["params"]["message"],
            json!([{"type":"text","data":{"text":"前后"}}])
        );
        ws.send(frame(json!({"echo":fallback["echo"],"status":"failed","retcode":400,"wording":"synthetic-guard"}))).await.unwrap();
        wait_until(dir, |s| s["receipts"][0]["retryable"] == true).await;
        let retry = json!({"op":"channel_retry","deliveryId":1});
        command(dir, &retry).unwrap();
        assert!(command(dir, &retry).is_err());
        let again = next(&mut ws).await;
        assert_eq!(again["params"], fallback["params"]);
        ws.send(frame(
            json!({"echo":again["echo"],"status":"ok","retcode":0}),
        ))
        .await
        .unwrap();
        wait_until(dir, |s| s["receipts"][0]["status"] == "sent").await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        ws.send(frame(event(2))).await.unwrap();
        let _ = next(&mut ws).await;
        drop(ws);
        wait_until(dir, |s| s["receipts"][0]["status"] == "uncertain").await;
        assert!(command(dir, &json!({"op":"channel_retry","deliveryId":2})).is_err());
    }
    command(dir, &json!({"op":"channel_stop"})).unwrap();
    assert_eq!(status(dir)["running"], false);
    drop(server);
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut request = start();
    request["listenPort"] = json!(port);
    command(dir, &request).unwrap();
    let mut ws_req = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    ws_req
        .headers_mut()
        .insert("authorization", "Bearer wrong".parse().unwrap());
    loop {
        match connect_async(ws_req.clone()).await {
            Err(tokio_tungstenite::tungstenite::Error::Io(e))
                if e.kind() == std::io::ErrorKind::ConnectionRefused =>
            {
                sleep(Duration::from_millis(10)).await
            }
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                assert_eq!(response.status(), 401);
                break;
            }
            _ => panic!("expected rejection"),
        }
    }
    ws_req
        .headers_mut()
        .insert("authorization", "Bearer synthetic-guard".parse().unwrap());
    let (mut socket, _) = connect_async(ws_req.clone()).await.unwrap();
    let login = next(&mut socket).await;
    socket
        .send(frame(
            json!({"echo":login["echo"],"status":"ok","retcode":0,"data":{"user_id":1}}),
        ))
        .await
        .unwrap();
    wait_until(dir, |s| s["connected"] == true).await;
    socket.send(frame(event(2))).await.unwrap();
    socket.send(frame(event(3))).await.unwrap();
    let send = next(&mut socket).await;
    socket
        .send(frame(
            json!({"echo":send["echo"],"status":"async","retcode":1}),
        ))
        .await
        .unwrap();
    wait_until(dir, |s| s["receipts"][0]["status"] == "uncertain").await;
    let group = |id: i64, message: &str| {
        frame(json!({"post_type":"message","self_id":1,
        "message_type":"group","user_id":2,"group_id":3,"message_id":id,"message":message}))
    };
    for (id, expected) in [(4, "前文\n第一次"), (5, "第二次")] {
        socket.send(group(2, "前文")).await.unwrap();
        let mention = if id == 4 {
            "[CQ:at,qq=1]第一次"
        } else {
            "[CQ:at,qq=1]第二次"
        };
        socket.send(group(id, mention)).await.unwrap();
        let reply = next(&mut socket).await;
        assert_eq!(reply["action"], "send_group_msg");
        assert_eq!(reply["params"]["message"][0]["data"]["text"], expected);
        socket
            .send(frame(
                json!({"echo":reply["echo"],"status":"ok","retcode":0}),
            ))
            .await
            .unwrap();
        wait_until(dir, |s| {
            s["receipts"][0]["status"] == "sent"
                && s["receipts"].as_array().unwrap().len() == id as usize
        })
        .await;
    }
    drop(socket);
    let (mut socket, _) = connect_async(ws_req).await.unwrap();
    let login = next(&mut socket).await;
    socket
        .send(frame(
            json!({"echo":login["echo"],"status":"ok","retcode":0,"data":{"user_id":1}}),
        ))
        .await
        .unwrap();
    wait_until(dir, |s| s["connected"] == true).await;
    socket.send(group(6, "能不能帮忙？")).await.unwrap();
    // Wait beyond the quiet interval, then verify the next mention is a new segment.
    assert!(
        timeout(Duration::from_millis(3500), socket.next())
            .await
            .is_err()
    );
    socket.send(group(7, "[CQ:at,qq=1]")).await.unwrap();
    assert!(
        timeout(Duration::from_millis(250), socket.next())
            .await
            .is_err()
    );
    socket.send(group(8, "重连后点名")).await.unwrap();
    let reply = next(&mut socket).await;
    assert_eq!(
        reply["params"]["message"][0]["data"]["text"],
        "[点名]\n重连后点名"
    );
    socket
        .send(frame(
            json!({"echo":reply["echo"],"status":"ok","retcode":0}),
        ))
        .await
        .unwrap();
    wait_until(dir, |s| {
        s["receipts"].as_array().unwrap().len() == 6 && s["receipts"][0]["status"] == "sent"
    })
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    command(dir, &json!({"op":"channel_stop"})).unwrap();
}

#[test]
fn managed_sticker_requires_current_unchanged_favorite() {
    use crate::protocol::{Delivery, Format};
    use base64::Engine;
    use bo_storage::chat::stickers;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    bo_storage::initialize(dir).unwrap();
    let media = "media/uploads/test/one.png";
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png)
        .unwrap();
    fs::create_dir_all(dir.join("media/uploads/test")).unwrap();
    fs::write(dir.join(media), &bytes).unwrap();
    stickers::add(dir, media, "开心", &bytes).unwrap();
    let list = stickers::list(dir).unwrap();
    let id = list["items"][0]["id"].as_str().unwrap();
    let delivery = Delivery {
        reply: Reply {
            bot: 1,
            peer: Peer::Group(3),
            text: format!("好呀 [[sticker:{id}]]"),
        },
        format: Format::Managed,
        image_description: None,
    };
    let (request, _) = delivery.prepare(dir).unwrap();
    assert_eq!(request["params"]["message"][0]["data"]["text"], "好呀");
    assert_eq!(
        request["params"]["message"][1]["data"]["file"],
        format!("base64://{png}")
    );
    assert!(stickers::resolve(dir, id, |_| Ok(vec![1, 2, 3])).is_none());
    stickers::remove(dir, id).unwrap();
    assert!(delivery.prepare(dir).is_err());
}
