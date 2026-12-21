use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

fn endpoint(base_url: &str) -> Endpoint {
    Endpoint {
        base_url: base_url.to_owned(),
        key: Vec::new(),
        timeout_seconds: 5,
    }
}

// 单次本地 HTTP 服务，读取整个请求后按字节分片发送合成响应。
async fn mock(status: u16, payload: &str) -> (Endpoint, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/", listener.local_addr().unwrap());
    let mime = if payload.starts_with('{') {
        "application/json"
    } else {
        "text/event-stream"
    };
    let headers = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\nLocation: /next\r\n\r\n",
        payload.len()
    );
    let payload = payload.as_bytes().to_vec();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            if socket.read_buf(&mut request).await.unwrap() == 0 {
                break;
            }
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let len = String::from_utf8_lossy(&request[..end])
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: ")?.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= end + 4 + len {
                    break;
                }
            }
        }
        socket.write_all(headers.as_bytes()).await.unwrap();
        for chunk in payload.chunks(7) {
            if socket.write_all(chunk).await.is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
        String::from_utf8(request).unwrap()
    });
    (endpoint(&url), handle)
}

fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn endpoint_policy() {
    for url in [
        "http://192.168.1.2",
        "http://[::]",
        "http://localhost.example",
        "https://a@example.invalid",
        "http://127.0.0.1?q=1",
        "https://example.invalid#x",
        "ftp://localhost",
    ] {
        assert_eq!(endpoint(url).url("models"), Err(Error::Endpoint));
    }
    for url in [
        "http://127.0.0.1:8080",
        "http://[::1]",
        "https://example.invalid",
    ] {
        assert!(endpoint(url).url("models").is_ok());
    }
    assert_eq!(
        endpoint("http://localhost/v1/")
            .url("models")
            .unwrap()
            .as_str(),
        "http://127.0.0.1/v1/models"
    );
}

#[tokio::test]
async fn list_and_non_stream_probe() {
    let (api, req) = mock(200, r#"{"data":[{"id":"b"},{"id":"a"},{"id":"b"}]}"#).await;
    assert_eq!(api.models().await.unwrap(), ["b", "a"]);
    assert!(req.await.unwrap().starts_with("GET /v1/models "));
    let (api, req) = mock(200, r#"{"choices":[{"message":{"content":"OK"}}]}"#).await;
    api.probe("model-a").await.unwrap();
    let request = req.await.unwrap();
    assert!(request.starts_with("POST /v1/chat/completions "));
    assert_eq!(body(&request)["stream"], false);
    assert_eq!(body(&request)["model"], "model-a");
}

#[tokio::test]
async fn errors_are_distinct_and_redacted() {
    for (status, expected) in [
        (401, Error::Auth),
        (302, Error::Redirect),
        (429, Error::RateLimit),
        (503, Error::ModelBusy),
        (408, Error::Timeout),
        (200, Error::Format),
    ] {
        let (api, _req) = mock(status, "private-response").await;
        let err = api.models().await.unwrap_err();
        assert_eq!(err, expected);
        assert!(!format!("{err:?} {err}").contains("private-response"));
    }
    assert_eq!(Error::classify(429, b"insufficient_quota"), Error::Quota);
    assert_eq!(
        Error::classify(400, b"context_length_exceeded"),
        Error::ContextOverflow
    );
    assert_eq!(
        Error::classify(400, b"unsupported image"),
        Error::ImageUnsupported
    );
}

#[tokio::test]
async fn actual_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut api = endpoint(&format!("http://{}", listener.local_addr().unwrap()));
    api.timeout_seconds = 1;
    assert_eq!(api.models().await, Err(Error::Timeout));
}

const CHAT: &str = concat!(
    "\u{feff}: ping\r\nevent: message\r\ndata:\r\n\r\n",
    "data: {\"choices\":[\r\ndata: {\"delta\":{\"content\":null,\"reasoning_content\":\"想\",\"reasoning\":\"想\"}}]}\r\n\r\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"\",\"reasoning_content\":null,\"reasoning\":\"法\"}}]}\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"你好\",\"reasoning\":false}}]}\n\n",
    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":120,\"completion_tokens\":30,\"prompt_tokens_details\":{\"cached_tokens\":40},\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
    "data: [DONE]\n\n"
);

#[tokio::test]
async fn stream_deltas_and_done() {
    let (api, req) = mock(200, CHAT).await;
    let mut text = String::new();
    let mut thinking = String::new();
    let message = api
        .stream(json!({"model":"test"}), |t, r| {
            text.push_str(t);
            thinking.push_str(r);
        })
        .await
        .unwrap();
    assert_eq!(text, "你好");
    assert_eq!(thinking, "想法");
    assert_eq!(
        message,
        json!({"role":"assistant", "content":text, "reasoning_content":thinking, "reasoning_tokens":3,
            "usage":{"input_tokens":120,"output_tokens":30,"cached_input_tokens":40}})
    );
    let request = body(&req.await.unwrap());
    assert_eq!(request["stream"], true);
    assert_eq!(request["stream_options"]["include_usage"], true);
    let (api, _req) = mock(200, CHAT.split_once("data: [DONE]").unwrap().0).await;
    assert_eq!(
        api.stream(json!({}), |_, _| {}).await,
        Err(Error::Interrupted)
    );
}

#[test]
fn decoder_handles_single_bytes_and_rejects_oversize() {
    let mut decoder = sse::Decoder::default();
    let mut deltas = Vec::new();
    let mut done = false;
    for byte in CHAT.as_bytes().chunks(1) {
        done = decoder
            .push(byte, |value| {
                deltas.push(value);
                Ok(())
            })
            .unwrap();
        if done {
            break;
        }
    }
    assert!(done);
    assert_eq!(deltas.len(), 4);
    assert_eq!(deltas[2]["choices"][0]["delta"]["content"], "你好");
    let mut decoder = sse::Decoder::default();
    assert_eq!(
        decoder.push(&vec![b'x'; sse::MAX_EVENT + 1], |_| Ok(())),
        Err(Error::TooLarge)
    );
    let mut decoder = sse::Decoder::default();
    assert_eq!(
        decoder.push(b"data: invalid\n\n", |_| Ok(())),
        Err(Error::Format)
    );
}

fn tools() -> Value {
    json!({"choices":[{"delta":{"tool_calls":[
        {"index":1,"id":"call-b","function":{"name":"read","arguments":"{"}},
        {"index":0,"id":"call-a","function":{"name":"look","arguments":"{\"a\":"}}
    ]}}]})
}

fn rest() -> Value {
    json!({"choices":[{"delta":{"tool_calls":[
        {"index":0,"function":{"name":"up","arguments":"1}"}},
        {"index":1,"function":{"arguments":"}"}}
    ]},"finish_reason":"tool_calls"}]})
}

#[tokio::test]
async fn tools_and_failure_continuation() {
    let response = format!("data: {}\n\ndata: {}\n\ndata: [DONE]", tools(), rest());
    let (api, _req) = mock(200, &response).await;
    let assistant = api
        .stream(json!({"model":"deepseek-test"}), |_, _| {})
        .await
        .unwrap();
    assert_eq!(
        assistant["tool_calls"][0],
        json!({"id":"call-a", "type":"function", "function":{"name":"lookup", "arguments":"{\"a\":1}"}})
    );
    assert_eq!(assistant["tool_calls"][1]["id"], "call-b");
    assert_eq!(assistant["tool_calls"][1]["function"]["arguments"], "{}");
    assert!(assistant.get("reasoning_content").is_none());
    let (api, req) = mock(200, CHAT).await;
    let response = api
        .stream(
            json!({"messages":[assistant,
                {"role":"tool","tool_call_id":"call-a","content":"{\"ok\":false}"},
                {"role":"tool","tool_call_id":"call-b","content":"{}"}
            ]}),
            |_, _| {},
        )
        .await
        .unwrap();
    assert_eq!(response["content"], "你好");
    let request = body(&req.await.unwrap());
    for (position, index) in [(1, 0), (2, 1)] {
        assert_eq!(
            request["messages"][position]["tool_call_id"],
            request["messages"][0]["tool_calls"][index]["id"]
        );
    }
}

#[test]
fn reasoning_check_after_final_usage() {
    for (enabled, tokens, fill, blocked) in [
        (false, 0, false, false),
        (false, 1, false, true),
        (true, 0, false, true),
        (true, 2, true, false),
    ] {
        let mut request = json!({"model":"deepseek-test","thinking":{"type": if enabled {"enabled"} else {"disabled"}},"reasoning_compatibility":{"fill_missing":fill}});
        let options = Options::prepare(&mut request).unwrap();
        let mut message = Message::default();
        for event in [
            tools(),
            rest(),
            json!({"choices":[],"usage":{"completion_tokens_details":{"reasoning_tokens":tokens}}}),
        ] {
            message.update(event, &options, &mut |_, _| {}).unwrap();
        }
        let result = message.finish(&options);
        if blocked {
            assert_eq!(result, Err(Error::ReasoningProtocol));
        } else if fill {
            assert_eq!(result.unwrap()["reasoning_content"], "");
        } else {
            assert!(result.unwrap().get("reasoning_content").is_none());
        }
    }
}

#[test]
fn mapped_reasoning_and_unindexed_signature_round_trip() {
    let config = json!({"response_field":"extra.thought","request_field":"reasoning"});
    let mut request = json!({"thinking":{"type":"enabled"},"reasoning_compatibility":config});
    let options = Options::prepare(&mut request).unwrap();
    assert!(request.get("reasoning_compatibility").is_none());
    let mut message = Message::default();
    for delta in [
        json!({"extra":{"thought":"分析"},"tool_calls":[{"id":"a","function":{"name":"read","arguments":"{"},"extra_content":{"google":{"thought_signature":"signature"}}}]}),
        json!({"tool_calls":[{"id":"b","function":{"name":"list","arguments":"{}"}}]}),
        json!({"tool_calls":[{"id":"a","function":{"arguments":"}"}}]}),
    ] {
        message
            .update(
                json!({"choices":[{"delta":delta}]}),
                &options,
                &mut |_, _| {},
            )
            .unwrap();
    }
    let assistant = message.finish(&options).unwrap();
    assert_eq!(
        assistant["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
        "signature"
    );
    let mut next = json!({"messages":[assistant],"reasoning_compatibility":config});
    Options::prepare(&mut next).unwrap();
    assert_eq!(next["messages"][0]["reasoning"], "分析");
    assert!(next["messages"][0].get("reasoning_content").is_none());
    for unsafe_path in ["__proto__.x", "x..y", "tool_calls", "content"] {
        let mut bad = json!({"reasoning_compatibility":{"response_field":unsafe_path}});
        assert!(matches!(Options::prepare(&mut bad), Err(Error::Request)));
    }
}
