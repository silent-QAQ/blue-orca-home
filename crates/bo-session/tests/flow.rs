//! 通过移动端和桌面共用的命令入口验证真实 SQLite 与回环 HTTP 服务之间的交互。
use bo_session::{Platform, execute, stop};
use bo_storage::providers::{self, Provider, SecretUpdate};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{Mutex, mpsc},
    thread,
    time::Duration,
};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(10);
const PROVIDER: &str = "fixture";

struct Local;
impl Platform for Local {
    fn seal(&self, _: Vec<u8>, _: Vec<u8>) -> Option<Vec<u8>> {
        Some(vec![1; 45])
    }

    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
        // 合成封装数据只在本机临时目录内使用。
        assert!(!context.is_empty());
        assert_eq!(envelope, vec![1; 45]);
        Some(vec![b'x'; 16])
    }
}

enum Reply {
    Json(Value),
    Complete(String),
    RateLimited,
    Pause,
}

fn sse(delta: Value) -> String {
    format!(
        "data: {}\r\n\r\n",
        json!({"choices":[{"index":0,"delta":delta}]})
    )
}

fn answer(text: &str) -> Reply {
    Reply::Complete(format!(
        "{}{}data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":20,\"completion_tokens\":3,\"prompt_tokens_details\":{{\"cached_tokens\":5}}}}}}\r\n\r\ndata: [DONE]\r\n\r\n",
        sse(json!({"reasoning_content":"模拟思考"})),
        sse(json!({"content":text}))
    ))
}

#[test]
fn retired_account_commands_and_stale_selections_cannot_create_a_connection() {
    let root = TempDir::new().unwrap();
    let dir = root.path();
    bo_storage::initialize(dir).unwrap();
    let call = |request| execute(dir, request, &Local, &|_, _| {});
    assert!(call(json!({"op":"account_status"})).is_err());
    // No model name: even a regression in provider lookup must not send a probe.
    let stale = json!({"op":"probe","provider_id":"dafeiyu_account"});
    assert_eq!(call(stale).unwrap_err(), "连接已停用或不存在");
    assert!(providers::list(dir).unwrap().is_empty());
}

#[test]
fn onebot_generation_never_commits_an_unconfirmed_answer() {
    use tungstenite::{Message, WebSocket};
    fn read(ws: &mut WebSocket<TcpStream>) -> Value {
        serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
    }
    fn send(ws: &mut WebSocket<TcpStream>, data: Value) {
        ws.send(Message::text(data.to_string())).unwrap();
    }
    let app = Fixture::new(vec![
        answer("未投递的候选"),
        answer("确认后入史 [[face:76]]"),
        answer("蓝色书包放在木桌旁"),
    ]);
    let model = app.bind("mock");
    app.run(json!({"op":"bind","purpose":"vision","model_id":model}));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let sid = "onebot:1:group:3";
    let history = || app.run(json!({"op":"history","session_id":sid}));
    bo_session::channel(
        app.root.path(),
        &json!({"op":"channel_start","mode":"forward",
        "wsUrl":format!("ws://{}",listener.local_addr().unwrap()),"accessToken":"synthetic-guard",
        "allowedUsers":[],"replyGroups":true,"groupAllowList":[3]}),
        std::sync::Arc::new(Local),
    )
    .unwrap();
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut ws = tungstenite::accept(stream).unwrap();
    let login = read(&mut ws);
    send(
        &mut ws,
        json!({"echo":login["echo"],"status":"ok","retcode":0,"data":{"user_id":1}}),
    );
    for (n, text) in [(1, "还记得我的蓝色书包吗"), (2, "上次那个候选是什么")] {
        if n == 2 {
            // Replaying an already journaled ID must not trigger a media RPC.
            send(
                &mut ws,
                json!({"post_type":"message","self_id":1,"message_type":"group",
                "message_id":1,"group_id":3,"user_id":2,"message":[
                    {"type":"at","data":{"qq":"1"}},
                    {"type":"image","data":{"file":"replay.png"}}]}),
            );
        }
        let mut message = json!([{"type":"at","data":{"qq":"1"}},
            {"type":"text","data":{"text":format!("{text} [[img:media/fake.png]]")}}]);
        if n == 2 {
            message
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"image","data":{"file":"mock.png"}}));
        }
        send(
            &mut ws,
            json!({"post_type":"message","self_id":1,"message_type":"group","message_id":n,
            "group_id":3,"user_id":2,"message":message}),
        );
        if n == 2 {
            let fetch = read(&mut ws);
            assert_eq!(fetch["action"], "get_image");
            assert_eq!(fetch["params"]["file"], "mock.png");
            let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
            send(
                &mut ws,
                json!({"echo":fetch["echo"],"status":"ok","retcode":0,
                "data":{"file":format!("base64://{png}"),"metadata":"x".repeat(256 * 1024)}}),
            );
        }
        let outgoing = read(&mut ws);
        assert_eq!(outgoing["action"], "send_group_msg");
        if n == 2 {
            assert_eq!(
                outgoing["params"]["message"],
                json!([
                    {"type":"text","data":{"text":"确认后入史"}},
                    {"type":"face","data":{"id":"76"}}
                ])
            );
        }
        let request = app.request();
        let prompt = request["messages"].to_string();
        let images = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["content"].as_array())
            .flatten()
            .filter(|part| part["type"] == "image_url")
            .count();
        assert_eq!(images, n - 1);
        assert_eq!(prompt.matches(text).count(), 1);
        assert!(!prompt.contains("未投递的候选"));
        assert_eq!(history().as_array().unwrap().len(), n);
        if n == 2 {
            let caption_request = app.request()["messages"].to_string();
            assert!(
                caption_request.contains("image_url") && caption_request.contains("只描述附件画面")
            );
            let before_ack = bo_storage::chat::command(
                app.root.path(),
                &json!({
                    "op":"context","session_id":sid,"sender_qq":"2","external":true,
                    "query":"还记得蓝色书包的照片吗","recall_tokens":800
                }),
            )
            .unwrap();
            assert!(before_ack["identity"]["image_memory"].is_null());
        }
        let (status, code) = if n == 1 { ("failed", 400) } else { ("ok", 0) };
        send(
            &mut ws,
            json!({"echo":outgoing["echo"],"status":status,"retcode":code}),
        );
    }
    let start = std::time::Instant::now();
    while app.run(json!({"op":"channel_status"}))["receipts"][0]["status"] != "sent" {
        assert!(start.elapsed() < WAIT);
        thread::sleep(Duration::from_millis(10));
    }
    app.run(json!({"op":"channel_stop"}));
    let rows = history();
    assert_eq!(rows.as_array().unwrap().len(), 3);
    assert_eq!(rows[2]["text"], "确认后入史 [[face:76]]");
    let recall = |sender: &str| {
        bo_storage::chat::command(
            app.root.path(),
            &json!({
                "op":"context", "session_id":sid, "sender_qq":sender, "external":true,
                "query":"上次那张图片", "recall_tokens":800
            }),
        )
        .unwrap()["identity"]["image_memory"]
            .clone()
    };
    let note = recall("2");
    let excerpt = note.as_str().unwrap();
    assert!(excerpt.contains("确认后入史") && !excerpt.contains("[["));
    assert!(
        excerpt.contains("当时的识图描述：蓝色书包放在木桌旁"),
        "{excerpt}"
    );
    assert!(recall("9").is_null());
    assert!(!rows.to_string().contains("未投递的候选"));
}

fn tool(id: &str, name: &str, args: Value) -> Reply {
    let first = sse(json!({"tool_calls":[{"index":0,"id":id,"type":"function",
        "function":{"name":name,"arguments":"{"}}]}));
    let rest =
        sse(json!({"tool_calls":[{"index":0,"function":{"arguments":&args.to_string()[1..]}}]}));
    Reply::Complete(format!(
        "{first}{rest}data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":10,\"completion_tokens\":2,\"prompt_tokens_details\":{{\"cached_tokens\":1}}}}}}\n\ndata: [DONE]\n\n"
    ))
}

#[test]
fn local_image_description_is_recalled_without_resending_old_pixels() {
    let app = Fixture::new(vec![
        answer("可以当头像"),
        answer("蓝色书包放在木桌旁"),
        answer("找到了"),
        answer("回答仍可保存"),
        Reply::RateLimited,
        answer("记忆已关闭"),
    ]);
    app.bind("mock");
    let image = app.run(json!({"op":"media_import","session":app.session,"mime":"image/png",
        "data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}));
    let send_image = |id: &str, text: &str| {
        let mut request = app.send(id, text);
        request["images"] = json!([image["id"]]);
        app.run(request)
    };
    assert_eq!(
        send_image("picture", "这张能当头像吗")["content"],
        "可以当头像"
    );
    assert!(app.request()["messages"].to_string().contains("image_url"));
    let description_request = app.request()["messages"].to_string();
    assert!(description_request.contains("image_url"));
    assert!(!description_request.contains("这张能当头像吗"));
    app.run(app.send("recall-picture", "还记得之前蓝色书包的照片吗"));
    let recall = app.request()["messages"].to_string();
    assert!(
        recall.contains("当时的识图描述：蓝色书包放在木桌旁"),
        "{recall}"
    );
    assert!(!recall.contains("image_url"));
    assert_eq!(
        send_image("no-description", "再看这张")["content"],
        "回答仍可保存"
    );
    assert_eq!(app.history().as_array().unwrap().len(), 6);
    assert!(!app.history().to_string().contains("蓝色书包放在木桌旁"));
    app.run(json!({"op":"save_settings","recall_tokens":0}));
    assert_eq!(
        send_image("memory-disabled", "再发一张")["content"],
        "记忆已关闭"
    );
    for _ in 0..3 {
        app.request();
    }
    assert!(app.requests.try_recv().is_err());
}

fn read_request(socket: &TcpStream) -> Option<Value> {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap() == 0 {
        return None;
    }
    let models = line.starts_with("GET /v1/models ");
    assert!(models || line.starts_with("POST /v1/chat/completions "));
    let mut size = 0;
    let mut authorized = false;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        if name.eq_ignore_ascii_case("content-length") {
            size = value.trim().parse::<usize>().unwrap();
        } else if name.eq_ignore_ascii_case("authorization") {
            authorized = value.trim() == format!("Bearer {}", "x".repeat(16));
        }
    }
    assert!(authorized);
    if models {
        return Some(Value::Null);
    }
    assert!((1..=1_048_576).contains(&size));
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).unwrap();
    Some(serde_json::from_slice(&bytes).unwrap())
}

struct Fixture {
    root: TempDir,
    session: String,
    requests: mpsc::Receiver<Value>,
    addr: SocketAddr,
    server: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new(script: Vec<Reply>) -> Self {
        let root = tempfile::tempdir().unwrap();
        bo_storage::initialize(root.path()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let provider = Provider {
            id: PROVIDER.into(),
            name: "模拟连接".into(),
            protocol: "openai-compatible".into(),
            base_url: format!("http://{addr}/v1"),
            enabled: true,
            timeout_seconds: 6,
            revision: 0,
            has_key: false,
        };
        providers::save(root.path(), &provider, SecretUpdate::Replace(vec![1; 45])).unwrap();
        let snapshot = execute(root.path(), json!({"op":"snapshot"}), &Local, &|_, _| {}).unwrap();
        let session = snapshot["sessions"][0]["id"].as_str().unwrap().to_owned();
        let (tx, requests) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut replies = script.into_iter();
            // 故意保持未结束的流打开，同时仍可接受追加导致的新请求。
            let mut pending = Vec::new();
            loop {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(WAIT)).unwrap();
                let Some(request) = read_request(&socket) else {
                    break;
                };
                let (mime, body, paused) = match replies.next() {
                    Some(Reply::RateLimited) => {
                        write!(socket,"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                        tx.send(request).unwrap();
                        continue;
                    }
                    Some(Reply::Json(value)) => ("application/json", value.to_string(), false),
                    Some(Reply::Complete(text)) => ("text/event-stream", text, false),
                    Some(Reply::Pause) => (
                        "text/event-stream",
                        sse(json!({"content":"半截草稿"})),
                        true,
                    ),
                    None => panic!("出现计划外的模型请求"),
                };
                let len = body.len() + usize::from(paused);
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}").unwrap();
                // The cancellation test may close the client socket as soon as it sees the request.
                tx.send(request).unwrap();
                if paused {
                    pending.push(socket);
                }
            }
        });
        Self {
            root,
            session,
            requests,
            addr,
            server: Some(server),
        }
    }

    fn run(&self, request: Value) -> Value {
        execute(self.root.path(), request, &Local, &|_, _| {}).unwrap()
    }

    fn bind(&self, name: &str) -> Value {
        let model = self.run(json!({"op":"put_model","provider_id":PROVIDER,"name":name}));
        self.run(json!({"op":"bind","purpose":"chat","model_id":model["id"]}));
        model["id"].clone()
    }

    fn agent(mut self) -> Self {
        self.session = self.run(json!({"op":"put_session","kind":"agent","title":"工具任务",
            "persona_id":"default","isolated":true}))["id"]
            .as_str()
            .unwrap()
            .to_owned();
        self
    }

    fn send(&self, turn: &str, text: &str) -> Value {
        json!({"op":"send","turn_id":turn,"session_id":self.session,"text":text})
    }

    fn history(&self) -> Value {
        self.run(json!({"op":"history","session_id":self.session}))
    }

    fn request(&self) -> Value {
        self.requests.recv_timeout(WAIT).unwrap()
    }

    fn facts(&self) -> Value {
        bo_storage::chat::command(
            self.root.path(),
            &json!({"op":"facts","session_id":self.session}),
        )
        .unwrap()
    }

    fn policy(&self, permission: &str, thinking: bool) {
        self.run(json!({"op":"save_settings","permission":permission,"thinking":thinking}));
    }

    fn decide(&self, id: &str, allow: bool) -> Result<Value, String> {
        execute(
            self.root.path(),
            json!({"op":"decide","id":id,"allow":allow}),
            &Local,
            &|_, _| {},
        )
    }

    fn paused_turn(&self, turn: &str, append: bool) -> Result<Value, String> {
        let dir = self.root.path();
        let request = self.send(turn, "原始提问");
        let (tx, rx) = mpsc::channel();
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                execute(dir, request, &Local, &|text, _| {
                    if text.contains("半截草稿") {
                        tx.send(()).unwrap();
                    }
                })
            });
            rx.recv_timeout(WAIT).expect("首个增量应在完整响应之前到达");
            if append {
                let accepted = self.run(json!({"op":"append","turn_id":turn,"text":"补充要求"}));
                assert_eq!(accepted["accepted"], true);
            } else {
                stop(turn);
            }
            worker.join().unwrap()
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 空连接解除 accept 阻塞。即使断言失败也收回服务线程。
        drop(TcpStream::connect(self.addr));
        let result = self.server.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

// 复用集成测试二进制，在独立进程中重新打开数据库，排除进程内缓存参与去重。
const REOPEN: &str = "BO_SESSION_FLOW_REOPEN";
fn check_reopened(dir: &std::path::Path) {
    let expected: Value =
        serde_json::from_str(&std::env::var("BO_SESSION_FLOW_EXPECTED").unwrap()).unwrap();
    let run = |request| execute(dir, request, &Local, &|_, _| {}).unwrap();
    bo_storage::initialize(dir).unwrap();
    let reopened = run(json!({"op":"snapshot"}));
    let turn = &expected["turn"];
    assert_eq!(reopened["sessions"][0]["id"], turn["session_id"]);
    assert_eq!(reopened["bindings"]["chat"], expected["binding"]);
    let history = || run(json!({"op":"history","session_id":turn["session_id"]}));
    assert_eq!(history(), expected["history"]);
    // 允许命令层直接返回已保存的回复或明确拒绝重复提交，均不得访问上游。
    if let Ok(saved) = execute(dir, turn.clone(), &Local, &|_, _| {
        panic!("已完成轮次不应再次流式生成")
    }) {
        assert!(saved["content"] == "第二轮回答" || saved["duplicate"] == true);
    }
    assert_eq!(history(), expected["history"]);
}

#[test]
fn list_probe_switch_and_resume_without_replaying_turn() {
    if let Some(dir) = std::env::var_os(REOPEN) {
        return check_reopened(std::path::Path::new(&dir));
    }
    let app = Fixture::new(vec![
        Reply::Json(json!({"data":[{"id":"one"},{"id":"two"}]})),
        Reply::Json(json!({"choices":[{"message":{"role":"assistant","content":"OK"}}]})),
        answer("第一轮回答"),
        answer("第二轮回答"),
    ]);
    let models = app.run(json!({"op":"remote_models","provider_id":PROVIDER}));
    assert_eq!(models, json!(["one", "two"]));
    assert!(app.request().is_null());
    assert_eq!(app.run(json!({"op":"snapshot"}))["models"], json!([]));
    app.run(json!({"op":"probe","provider_id":PROVIDER,"name":"one"}));
    let probe = app.request();
    assert_eq!(probe["model"], "one");
    assert_eq!(probe["stream"], false);
    assert_eq!(app.history(), json!([]));

    app.bind("one");
    let deltas = Mutex::new((String::new(), String::new()));
    let first = execute(
        app.root.path(),
        app.send("switch-first", "第一轮提问"),
        &Local,
        &|text, thought| {
            let mut seen = deltas.lock().unwrap();
            seen.0.push_str(text);
            seen.1.push_str(thought);
        },
    )
    .unwrap();
    let (text, thought) = deltas.into_inner().unwrap();
    assert_eq!(text, "第一轮回答");
    assert_eq!(thought, "模拟思考");
    assert_eq!(first["content"], text);
    assert_eq!(first["reasoning"], thought);
    let sent = app.request();
    assert_eq!(sent["model"], "one");
    assert_eq!(sent["stream"], true);

    let second_id = app.bind("two");
    let turn = app.send("switch-second", "第二轮提问");
    assert_eq!(app.run(turn.clone())["content"], "第二轮回答");
    let sent = app.request();
    assert_eq!(sent["model"], "two");
    let messages = sent["messages"].to_string();
    for part in ["第一轮提问", "第一轮回答", "第二轮提问"] {
        assert!(messages.contains(part));
    }
    assert!(!messages.contains("模拟思考"));
    let history = app.history();
    assert_eq!(history.as_array().unwrap().len(), 4);
    for (row, expected) in history.as_array().unwrap().iter().zip([
        "第一轮提问",
        "第一轮回答",
        "第二轮提问",
        "第二轮回答",
    ]) {
        assert_eq!(row["text"], expected);
    }
    let expected = json!({"turn":turn,"binding":second_id,"history":history});
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "list_probe_switch_and_resume_without_replaying_turn",
        ])
        .env(REOPEN, app.root.path())
        .env("BO_SESSION_FLOW_EXPECTED", expected.to_string())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(app.requests.try_recv().is_err());
    assert_eq!(app.history(), history);
}

fn tool_result(request: &Value, id: &str, name: &str) -> Value {
    let messages = request["messages"].as_array().unwrap();
    let assistant = messages
        .iter()
        .find(|m| m["role"] == "assistant" && m["tool_calls"][0]["id"] == id)
        .unwrap();
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], name);
    let replies: Vec<_> = messages
        .iter()
        .filter(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .collect();
    assert_eq!(replies.len(), 1);
    serde_json::from_str(replies[0]["content"].as_str().unwrap()).unwrap()
}

fn check_tool(request: &Value, id: &str, name: &str) -> Value {
    let result = tool_result(request, id, name);
    assert_eq!(result["ok"], true);
    result
}

#[test]
fn tool_rounds_write_once_then_recall_prior_conversation() {
    let app = Fixture::new(vec![
        tool("write-1", "remember_fact", json!({"text":"喜欢青瓷"})),
        answer("记住了"),
        tool("read-1", "recall_memory", json!({"query":"青瓷"})),
        answer("你喜欢青瓷"),
    ])
    .agent();
    app.bind("deepseek-test");
    app.run(json!({"op":"save_settings","permission":"full"}));
    let first = app.run(app.send("tool-write", "我喜欢青瓷，请记下来"));
    assert_eq!(first["content"], "记住了");
    assert_eq!(
        first["usage"],
        json!({"input_tokens":30,"output_tokens":5,"cached_input_tokens":6})
    );
    assert!(app.request()["tools"].to_string().contains("remember_fact"));
    check_tool(&app.request(), "write-1", "remember_fact");
    let facts = app.facts();
    assert_eq!(facts.as_array().unwrap().len(), 1);
    assert_eq!(facts[0]["text"], "喜欢青瓷");
    let second = app.run(app.send("tool-read", "回忆一下我的偏好"));
    assert_eq!(second["content"], "你喜欢青瓷");
    let initial = app.request();
    assert!(initial["tools"].to_string().contains("recall_memory"));
    assert!(!initial["messages"].to_string().contains("write-1"));
    let result = check_tool(&app.request(), "read-1", "recall_memory");
    assert!(result.to_string().contains("青瓷"));
    let history = app.history();
    assert_eq!(history.as_array().unwrap().len(), 4);
    assert_eq!(history[1]["text"], "记住了");
    assert_eq!(history[3]["text"], "你喜欢青瓷");
}

fn remember(id: &str, text: &str) -> Reply {
    tool(id, "remember_fact", json!({"text":text}))
}

enum Decision {
    Allow,
    Deny,
    Revoke,
    Stop,
}

// 在独立线程里发送，主线程通过公开命令等待审批出现。断言失败也必须解除等待。
struct CancelOnDrop<'a>(&'a str);
impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        stop(self.0);
    }
}

#[test]
fn structured_plugin_requires_approval_even_in_full_mode() {
    exercise_plugin_approval(false);
}

#[test]
fn scheduled_plugin_requires_approval_before_execution() {
    exercise_plugin_approval(true);
}

fn exercise_plugin_approval(scheduled: bool) {
    use sha2::{Digest, Sha256};
    let hash = format!("{:x}", Sha256::digest(b"demo.task\0save"));
    let name = format!("wasm_save_{}", &hash[..32]);
    let args = json!({"title":"整理资料","priority":"普通","done":false});
    let app = Fixture::new(vec![
        tool("save-1", &name, args.clone()),
        answer("保存完成"),
    ])
    .agent();
    app.bind("mock");
    app.policy("full", false);
    app.run(
        serde_json::from_str(include_str!("../../bo-plugin/examples/task/package.json")).unwrap(),
    );
    app.run(json!({"op":"plugin_grant","id":"demo.task","permission":"kv"}));
    let turn = "task-card-approval";
    let request = app.send(turn, "保存任务");
    let dir = app.root.path();
    if scheduled {
        app.run(json!({"op":"add_plan","session_id":app.session,"task":"保存任务","minutes":5,"delay":0}));
    }
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            if scheduled {
                bo_session::run_due_plan(dir, &Local).map(|ran| json!({"ran":ran}))
            } else {
                execute(dir, request, &Local, &|_, _| {})
            }
        });
        let _cancel = (!scheduled).then(|| CancelOnDrop(turn));
        let initial = app.request();
        let tools = initial["tools"].as_array().unwrap();
        let save = tools
            .iter()
            .find(|t| t["function"]["name"] == name)
            .unwrap();
        assert_eq!(
            save["function"]["parameters"]["properties"]["done"]["type"],
            "boolean"
        );
        assert!(!initial["tools"].to_string().contains("wasm_last_"));
        let deadline = std::time::Instant::now() + WAIT;
        let pending = loop {
            let list = app.run(json!({"op":"approvals"}));
            if !list[0].is_null() {
                break list[0].clone();
            }
            assert!(!worker.is_finished() && std::time::Instant::now() < deadline);
            thread::park_timeout(Duration::from_millis(10));
        };
        assert_eq!(pending["plugin"]["input"], args.to_string());
        assert_eq!(pending["permissions"], json!(["kv"]));
        assert_eq!(pending["session_id"], app.session);
        assert!(!worker.is_finished());
        app.run(json!({"op":"decide","id":pending["id"],"allow":true,"approved":["kv"]}));
        let reply = worker.join().unwrap().unwrap();
        if scheduled {
            assert_eq!(reply["ran"], true);
            assert_eq!(
                app.run(json!({"op":"plans","session_id":app.session}))[0]["status"],
                "完成"
            );
        } else {
            assert_eq!(reply["content"], "保存完成");
        }
        assert_eq!(
            check_tool(&app.request(), "save-1", &name)["untrusted_plugin_output"],
            "整理资料"
        );
    });
}

#[test]
fn community_draft_approval_and_revision() {
    for (turn, allow) in [("community-deny", false), ("community-allow", true)] {
        let mut draft = json!({"kind":"heybox_post","target":"",
            "topic":"流畅度","angle":"帧率对比","body":"提升 30%","source":""});
        let app = Fixture::new(vec![
            tool("draft-1", "community_draft", draft.clone()),
            answer("已处理"),
        ])
        .agent();
        app.bind("one");
        app.policy("ask", false);
        let request = app.send(turn, "请起草帖子");
        let dir = app.root.path();
        let list = || app.run(json!({"op":"community_drafts","session_id":app.session}));
        thread::scope(|scope| {
            let worker = scope.spawn(move || execute(dir, request, &Local, &|_, _| {}));
            let _cancel = CancelOnDrop(turn);
            assert!(
                app.request()["tools"]
                    .to_string()
                    .contains("community_draft")
            );
            let deadline = std::time::Instant::now() + WAIT;
            loop {
                let pending = app.run(json!({"op":"approvals"}));
                if let Some(id) = pending[0]["id"].as_str() {
                    let detail = pending[0]["detail"].as_str().unwrap();
                    for part in [
                        "小黑盒帖子",
                        "流畅度",
                        "帧率对比",
                        "提升 30%",
                        "来源：无",
                        "请补充来源",
                    ] {
                        assert!(detail.contains(part), "{detail}");
                    }
                    assert_eq!(list(), json!([]));
                    app.decide(id, allow).unwrap();
                    break;
                }
                assert!(!worker.is_finished() && std::time::Instant::now() < deadline);
                thread::park_timeout(Duration::from_millis(10));
            }
            worker.join().unwrap().unwrap();
        });
        assert_eq!(
            tool_result(&app.request(), "draft-1", "community_draft")["ok"],
            allow
        );
        let rows = list();
        if !allow {
            assert_eq!(rows, json!([]));
            continue;
        }
        assert_eq!(rows[0]["body"], draft["body"]);
        let change = |action: &str, version: i64, content: &Value| {
            execute(
                dir,
                json!({
            "op":"change_community_draft","session_id":app.session,"id":rows[0]["id"],
            "version":version,"action":action,"draft":content}),
                &Local,
                &|_, _| {},
            )
        };
        assert!(change("handoff", 1, &Value::Null).is_err());
        draft["body"] = json!("画面更流畅了");
        change("edit", 1, &draft).unwrap();
        assert!(change("handoff", 1, &Value::Null).is_err());
        assert_eq!(
            change("handoff", 2, &Value::Null).unwrap()["body"],
            draft["body"]
        );
        assert_eq!(list()[0]["state"], "unknown");
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn qzone_agent_reads_then_saves_a_reviewable_reply() {
    const CHILD: &str = "BO_FLOW_QZONE_CHILD";
    const POST: &str = "https://user.qzone.qq.com/789/mood/test-post";
    const TARGET: &str =
        "https://user.qzone.qq.com/789/mood/test-post?comment_id=parent-7&comment_uin=456";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "qzone_agent_reads_then_saves_a_reviewable_reply"])
            .env(CHILD, "1")
            .env(
                "ORCA_NAPCAT_URL",
                format!("http://{}", listener.local_addr().unwrap()),
            )
            .env("ORCA_NAPCAT_ACCOUNT", "123")
            .env("ORCA_NAPCAT_TOKEN", "fixture-token")
            .spawn()
            .unwrap();
        let mut child = status;
        let deadline = std::time::Instant::now() + WAIT;
        let result = (|| {
            let actions = [
                ("get_login_info", json!({}), json!({"user_id":123})),
                (
                    "get_qzone_msg_list",
                    json!({"target_uin":"789","pos":0,"num":10}),
                    json!({"msglist":[{"tid":"test-post","content":"拍到了晚霞","time":1700000000},
                        {"tid":"bad/id","content":"无效目标","time":1700000001}]}),
                ),
                ("get_login_info", json!({}), json!({"user_id":123})),
                ("get_login_info", json!({}), json!({"user_id":123})),
                (
                    "get_qzone_msg_detail",
                    json!({"tid":"test-post","target_uin":"789","pos":0,"num":20}),
                    json!({"tid":"test-post","content":"拍到了晚霞","comment_num":1,"comments":[
                        {"comment_id":"parent-7","uin":456,"name":"访客","content":"云层好漂亮"}]}),
                ),
                ("get_login_info", json!({}), json!({"user_id":123})),
            ];
            for (action, expected, data) in actions {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if child.try_wait()?.is_some() || std::time::Instant::now() >= deadline
                            {
                                return Err(std::io::Error::other("未收到预期的 NapCat 请求"));
                            }
                            thread::park_timeout(Duration::from_millis(10));
                        }
                        Err(e) => return Err(e),
                    }
                };
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(WAIT))?;
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line)?;
                assert_eq!(line.trim(), format!("POST /{action} HTTP/1.1"));
                let (mut length, mut authorized) = (0, false);
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line)?, 0);
                    let header = line.trim();
                    if header.is_empty() {
                        break;
                    }
                    let (key, value) = header.split_once(':').unwrap();
                    if key.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                    if key.eq_ignore_ascii_case("authorization") {
                        authorized = value.trim() == "Bearer fixture-token";
                    }
                }
                assert!(authorized);
                assert!((1..=1024).contains(&length));
                let mut body = vec![0; length];
                reader.read_exact(&mut body)?;
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
                let body = json!({"status":"ok","retcode":0,"data":data}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().unwrap();
        result.unwrap();
        assert!(status.success());
        assert!(listener.accept().is_err(), "只读起草期间不应调用发布接口");
        return;
    }
    let draft = json!({"kind":"qzone_reply","target":TARGET,"source":"",
        "topic":"晚霞","angle":"回应云层","body":"云层被染成了橘色。"});
    let app = Fixture::new(vec![
        tool("read-denied", "qzone_comments", json!({"url":POST})),
        answer("未读取"),
        tool("list-posts", "qzone_posts", json!({"owner":"789"})),
        tool("read-allowed", "qzone_comments", json!({"url":POST})),
        tool("reply-draft", "community_draft", draft.clone()),
        answer("已保存草稿"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    for (turn, allow, call_id) in [
        ("qzone-denied", false, "read-denied"),
        ("qzone-allowed", true, "read-allowed"),
    ] {
        let request = app.send(turn, "读取指定说说的评论并起草回复");
        let dir = app.root.path();
        thread::scope(|scope| {
            let worker = scope.spawn(move || execute(dir, request, &Local, &|_, _| {}));
            let _cancel = CancelOnDrop(turn);
            assert!(
                app.request()["tools"]
                    .to_string()
                    .contains("qzone_comments")
            );
            let deadline = std::time::Instant::now() + WAIT;
            let steps: &[&str] = if allow {
                &["qzone_posts", "qzone_comments"]
            } else {
                &["qzone_comments"]
            };
            for &step in steps {
                loop {
                    let pending = app.run(json!({"op":"approvals"}));
                    if let Some(id) = pending[0]["id"].as_str() {
                        assert_eq!(pending[0]["name"], step);
                        assert!(
                            pending[0]["detail"]
                                .as_str()
                                .unwrap()
                                .contains(if step == "qzone_posts" { "789" } else { POST })
                        );
                        app.decide(id, allow).unwrap();
                        break;
                    }
                    assert!(!worker.is_finished() && std::time::Instant::now() < deadline);
                    thread::park_timeout(Duration::from_millis(10));
                }
            }
            worker.join().unwrap().unwrap();
        });
        if allow {
            let list = tool_result(&app.request(), "list-posts", "qzone_posts");
            assert_eq!(list["result"]["posts"][0]["url"], POST);
            assert_eq!(list["result"]["omitted"], 1);
        }
        let result = tool_result(&app.request(), call_id, "qzone_comments");
        assert_eq!(result["ok"], allow);
        let rows = || app.run(json!({"op":"community_drafts","session_id":app.session}));
        if allow {
            assert_eq!(result["result"]["comments"][0]["target"], TARGET);
            assert_eq!(
                tool_result(&app.request(), "reply-draft", "community_draft")["ok"],
                true
            );
            assert_eq!(rows()[0]["state"], "draft");
            assert_eq!(rows()[0]["target"], TARGET);
            assert_eq!(rows()[0]["body"], draft["body"]);
        } else {
            assert_eq!(rows(), json!([]));
        }
    }
}

fn approval_flow(turn: &str, decision: Decision) {
    let app = Fixture::new(vec![
        remember("pending-write", "偏好蓝色"),
        answer("已处理"),
    ])
    .agent();
    app.bind("one");
    app.policy("ask", false);
    let request = app.send(turn, "请记住我偏好蓝色");
    let dir = app.root.path();
    let result = thread::scope(|scope| {
        let worker = scope.spawn(move || execute(dir, request, &Local, &|_, _| {}));
        let _cancel = CancelOnDrop(turn);
        let initial = app.request();
        assert!(initial["tools"].to_string().contains("remember_fact"));
        let deadline = std::time::Instant::now() + WAIT;
        let pending = loop {
            let list = app.run(json!({"op":"approvals"}));
            let approvals = list.as_array().unwrap();
            if !approvals.is_empty() {
                assert_eq!(approvals.len(), 1);
                break approvals[0].clone();
            }
            assert!(!worker.is_finished(), "等待审批前请求已结束");
            assert!(std::time::Instant::now() < deadline, "审批未在时限内出现");
            thread::park_timeout(Duration::from_millis(10));
        };
        assert_eq!(pending["session_id"], app.session);
        assert_eq!(pending["name"], "remember_fact");
        assert!(pending["detail"].is_string());
        assert_eq!(app.facts(), json!([]));
        let id = pending["id"].as_str().unwrap();
        match decision {
            Decision::Allow => {
                app.decide(id, true).unwrap();
            }
            Decision::Deny => {
                app.decide(id, false).unwrap();
            }
            Decision::Revoke => {
                // 切换为 off 后，旧审批可能已作废，也可能由工具执行入口复核权限。
                app.policy("off", false);
                let _ = app.decide(id, true);
            }
            Decision::Stop => stop(turn),
        }
        let result = worker.join().unwrap();
        assert_eq!(app.run(json!({"op":"approvals"})), json!([]));
        assert!(app.decide(id, true).is_err(), "已结束的审批不应再次生效");
        result
    });
    if matches!(decision, Decision::Allow) {
        assert_eq!(result.unwrap()["content"], "已处理");
        check_tool(&app.request(), "pending-write", "remember_fact");
        let facts = app.facts();
        assert_eq!(facts.as_array().unwrap().len(), 1);
        assert_eq!(facts[0]["text"], "偏好蓝色");
        return;
    }
    assert_eq!(app.facts(), json!([]));
    if matches!(decision, Decision::Stop) {
        let error = result.unwrap_err();
        assert!(error.contains("停止") || error.contains("取消"));
        assert_eq!(app.history(), json!([]));
        assert!(app.requests.try_recv().is_err());
    } else {
        check_denied(&app, result, "pending-write");
    }
}

fn check_denied(app: &Fixture, result: Result<Value, String>, id: &str) {
    // 拒绝后可显式中止本轮，也可将失败结果交给模型继续回答。
    if let Ok(reply) = result {
        assert_eq!(reply["content"], "已处理");
        assert_eq!(
            tool_result(&app.request(), id, "remember_fact")["ok"],
            false
        );
    } else {
        assert_eq!(app.history(), json!([]));
    }
    assert_eq!(app.facts(), json!([]));
    assert_eq!(app.run(json!({"op":"approvals"})), json!([]));
}

#[test]
fn ask_allows_only_the_approved_write() {
    approval_flow("approve-once", Decision::Allow);
}

#[test]
fn ask_denial_prevents_write() {
    approval_flow("deny-write", Decision::Deny);
}

#[test]
fn ask_revocation_overrides_stale_approval() {
    approval_flow("revoke-write", Decision::Revoke);
}

#[test]
fn stop_during_approval_invalidates_decision_and_discards_turn() {
    approval_flow("stop-approval", Decision::Stop);
}

#[test]
fn off_hides_tools_and_rejects_unsolicited_calls() {
    let app = Fixture::new(vec![
        remember("unsolicited", "禁用时不写入"),
        answer("已处理"),
    ])
    .agent();
    app.bind("one");
    app.policy("off", false);
    let result = execute(
        app.root.path(),
        app.send("tools-off", "你好"),
        &Local,
        &|_, _| {},
    );
    let request = app.request();
    assert!(request["tools"].is_null() || request["tools"] == json!([]));
    check_denied(&app, result, "unsolicited");
}

#[test]
fn full_limits_writes_across_multiple_model_calls_in_one_turn() {
    let app = Fixture::new(vec![
        remember("first", "喜欢海边"),
        remember("second", "喜欢山顶"),
        answer("已处理"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    let response = app.run(app.send("full-twice", "更新偏好"));
    assert_eq!(response["content"], "已处理");
    app.request();
    check_tool(&app.request(), "first", "remember_fact");
    let final_request = app.request();
    assert_eq!(
        tool_result(&final_request, "second", "remember_fact")["ok"],
        false
    );
    let facts = app.facts();
    assert_eq!(facts.as_array().unwrap().len(), 1);
    assert_eq!(facts[0]["text"], "喜欢海边");
    assert_eq!(app.history().as_array().unwrap().len(), 2);
}

#[test]
fn thinking_without_reasoning_blocks_tool_before_write() {
    let app = Fixture::new(vec![remember("missing-reasoning", "不应落库")]).agent();
    app.bind("one");
    app.policy("full", true);
    let error = execute(
        app.root.path(),
        app.send("missing-reasoning", "请记一件事"),
        &Local,
        &|_, _| {},
    )
    .unwrap_err();
    assert_eq!(app.request()["thinking"]["type"], "enabled");
    assert!(error.contains("reasoning_content"));
    assert_eq!(app.facts(), json!([]));
    assert_eq!(app.history(), json!([]));
    assert!(app.requests.try_recv().is_err());
}

#[test]
fn stop_discards_partial_content_and_releases_session() {
    let app = Fixture::new(vec![Reply::Pause, answer("恢复正常")]);
    app.bind("one");
    let error = app.paused_turn("cancel-stream", false).unwrap_err();
    assert!(error.contains("停止") || error.contains("取消"));
    assert_eq!(app.history(), json!([]));
    assert_eq!(
        app.run(app.send("after-cancel", "新的问题"))["content"],
        "恢复正常"
    );
    app.request();
    let followup = app.request();
    assert!(!followup["messages"].to_string().contains("半截草稿"));
    assert_eq!(app.history().as_array().unwrap().len(), 2);
}

#[test]
fn append_replaces_inflight_generation_and_commits_single_pair() {
    let app = Fixture::new(vec![Reply::Pause, answer("合并后的回答")]);
    app.bind("one");
    let reply = app.paused_turn("append-stream", true).unwrap();
    assert_eq!(reply["content"], "合并后的回答");
    let initial = app.request()["messages"].to_string();
    assert!(!initial.contains("补充要求"));
    let merged = app.request()["messages"].to_string();
    assert!(merged.contains("原始提问") && merged.contains("补充要求"));
    assert!(!merged.contains("半截草稿"));
    let history = app.history();
    assert_eq!(history.as_array().unwrap().len(), 2);
    let user = history[0]["text"].as_str().unwrap();
    assert!(user.contains("原始提问") && user.contains("补充要求"));
    assert_eq!(history[1]["text"], "合并后的回答");
    assert_eq!(history[1]["turn_id"], "append-stream");
    assert!(
        execute(
            app.root.path(),
            json!({"op":"append","turn_id":"append-stream","text":"迟到的追加"}),
            &Local,
            &|_, _| {}
        )
        .is_err()
    );
}

#[test]
fn failover_before_output_rebuilds_profile_and_labels_app_owner() {
    let fixture = Fixture::new(vec![answer("完成")]);
    let first = fixture.bind("small");
    let second = fixture.bind("large");
    fixture.run(json!({"op":"bind","purpose":"chat","model_ids":[first,second]}));
    fixture.run(json!({"op":"model_profile","model_id":first,"expected_revision":0,"profile":{"context_tokens":1024}}));
    fixture.run(json!({"op":"model_profile","model_id":second,"expected_revision":0,"profile":{"context_tokens":1000000}}));
    fixture.run(json!({"op":"save_people","revision":0,"owner":{"address":"合成测试地址"},"enabled":true,"share_owner":false,"qq_allowlist":[]}));
    fixture.policy("off", false);
    fixture.run(fixture.send("route-small-large", &"好".repeat(1500)));
    let request = fixture.request();
    assert_eq!(request["model"], "large");
    assert!(request.to_string().contains("当前对话者是主人"));
    assert!(!request.to_string().contains("合成测试地址"));
    assert_eq!(fixture.history().as_array().unwrap().len(), 2);
}

#[test]
fn custom_avatar_only_accepts_registered_names_and_hides_markers() {
    let f = Fixture::new(vec![answer("[[live2d:unknown]][[live2d:开心点头]]你好")]);
    f.bind("local");
    let mut request = f.send("custom-motion", "测试");
    request["avatar_actions"] = json!([
        "nod",
        "blink",
        "tilt",
        "stars",
        "wink",
        "开心点头",
        "bad]]\ninject"
    ]);
    let reply = f.run(request);
    let prompt = f.request()["messages"][0]["content"].to_string();
    assert!(prompt.contains("开心点头"));
    assert!(!prompt.contains("inject"));
    assert_eq!(reply["avatar_action"], "开心点头");
    assert_eq!(reply["content"], "你好");
    assert!(!f.history().to_string().contains("[[live2d:"));
}

#[test]
fn rate_limit_switches_models_once_and_records_one_exchange() {
    let f = Fixture::new(vec![Reply::RateLimited, answer("[[live2d:nod]]备用答复")]);
    let a = f.bind("primary");
    let b = f.bind("secondary");
    f.run(json!({"op":"bind","purpose":"chat","model_ids":[a,b]}));
    let mut request = f.send("rate-limit", "测试");
    request["avatar_actions"] = json!(["blink", "nod"]);
    let reply = f.run(request);
    assert_eq!(reply["content"], "备用答复");
    assert_eq!(reply["avatar_action"], "nod");
    assert_eq!(reply["model"], "secondary");
    assert_eq!(
        reply["model_fallbacks"],
        json!([{"from":"primary","reason":"限流"}])
    );
    assert_eq!(
        reply["usage"],
        json!({"input_tokens":20,"output_tokens":3,"cached_input_tokens":5})
    );
    assert_eq!(f.request()["model"], "primary");
    let sent = f.request();
    assert_eq!(sent["model"], "secondary");
    assert!(
        sent["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("blink、nod")
    );
    assert!(!f.history().to_string().contains("[[live2d:"));
    assert_eq!(f.history().as_array().unwrap().len(), 2);
}

#[test]
fn ordinary_chat_cannot_opt_into_tools_with_full_permissions() {
    let app = Fixture::new(vec![remember("unoffered", "不得写入")]);
    app.bind("one");
    app.policy("full", false);
    let mut req = app.send("pure-chat", "闲聊");
    req["kind"] = json!("agent");
    let result = execute(app.root.path(), req, &Local, &|_, _| {});
    assert!(app.request()["tools"].is_null());
    assert!(result.is_err());
    assert_eq!(app.facts(), json!([]));
    assert_eq!(app.history(), json!([]));
}

#[test]
fn avatar_design_uses_fresh_conversations_without_chat_or_tools() {
    let draft = r##"{"api":1,"outfit":{"pieces":{"sleeve":"#112233"}}}"##;
    let app = Fixture::new(vec![answer("私聊回复"), answer(draft), answer(draft)]);
    app.bind("one");
    app.policy("full", false);
    app.run(app.send("before-design", "主会话草图"));
    app.request();
    let before = app.history();
    let mut ids = Vec::new();
    for turn in ["design-one", "design-two"] {
        let reply = app.run(json!({"op":"avatar_design","avatar_id":"dafeiyu",
            "goal":"衣袖换色","text":"设计协议和要求","turn_id":turn}));
        let sent = app.request();
        assert!(sent["tools"].is_null());
        assert_eq!(sent["messages"].as_array().unwrap().len(), 2);
        assert_eq!(sent["messages"][1]["content"], "设计协议和要求");
        let sid = reply["session_id"].clone();
        let pair = app.run(json!({"op":"history","session_id":sid}));
        assert_eq!(pair[0]["text"], "衣袖换色");
        assert_eq!(pair[1]["text"], draft);
        ids.push(sid);
    }
    assert_ne!(ids[0], ids[1]);
    assert_eq!(app.history(), before);
    let snap = app.run(json!({"op":"snapshot"}));
    assert_eq!(snap["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(snap["designs"].as_array().unwrap().len(), 2);
}

#[test]
fn due_plan_calls_memory_tool_without_running_future_plan() {
    let app = Fixture::new(vec![
        answer("已记录学习主题"),
        tool("plan-recall", "recall_memory", json!({"query":"青瓷"})),
        answer("已查到青瓷学习记录"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    app.run(app.send("study-topic", "学习青瓷烧制"));
    app.request();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    app.run(
        json!({"op":"add_plan","session_id":app.session,"task":"未来任务",
        "minutes":60,"first_at":now+3600}),
    );
    let idle = app.run(json!({"op":"plan_tick"}));
    assert_eq!(idle["ran"], false);
    assert_eq!(idle["has"], true);
    assert!((3590..=3600).contains(&idle["wait_seconds"].as_i64().unwrap()));
    app.run(
        json!({"op":"add_plan","session_id":app.session,"task":"检索青瓷记录",
        "minutes":5,"delay":0}),
    );
    assert_eq!(app.run(json!({"op":"plan_tick"}))["ran"], true);
    let initial = app.request();
    assert!(initial["messages"].to_string().contains("检索青瓷记录"));
    let result = check_tool(&app.request(), "plan-recall", "recall_memory");
    assert!(result.to_string().contains("学习青瓷烧制"));
    assert_eq!(app.run(json!({"op":"plan_tick"}))["ran"], false);
    let plans = app.run(json!({"op":"plans","session_id":app.session}));
    assert_eq!(plans[0]["status"], "完成");
    assert_eq!(plans[1]["due"], now + 3600);
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn scheduled_browse_saves_evidence_and_recalls_it_in_a_later_turn() {
    const URL: &str = "https://example.org/forum/thread";
    const NOTE: &str = "窑炉升温用时30分钟";
    struct Host(Mutex<Vec<Value>>);
    impl bo_session::WebView for Host {
        fn browser_request(&self, raw: String) -> Option<String> {
            let request: Value = serde_json::from_str(&raw).unwrap();
            let op = request["op"].as_str().unwrap();
            let response = match op {
                "start" => {
                    assert_eq!(request["url"], URL);
                    Some(
                        json!({"url":URL,"text":NOTE,"evidence_text":NOTE,
                        "viewer_comments":["升温用时40分钟"]})
                        .to_string(),
                    )
                }
                "stop" => None,
                _ => panic!("unexpected browser operation: {op}"),
            };
            self.0.lock().unwrap().push(request);
            response
        }
    }
    impl Platform for Host {
        fn webview(&self) -> Option<&dyn bo_session::WebView> {
            Some(self)
        }
        fn seal(&self, context: Vec<u8>, plain: Vec<u8>) -> Option<Vec<u8>> {
            Local.seal(context, plain)
        }
        fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
            Local.decrypt(context, envelope)
        }
    }
    let app = Fixture::new(vec![
        tool("open", "browse_page", json!({"url":URL})),
        tool(
            "bad",
            "save_study_note",
            json!({"sources":URL,"body":"窑炉升温用时40分钟"}),
        ),
        tool(
            "good",
            "save_study_note",
            json!({"sources":URL,"body":NOTE}),
        ),
        answer("笔记已保存"),
        answer("找到了学习笔记"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    app.run(json!({"op":"add_plan","session_id":app.session,
        "task":"阅读窑炉升温论坛帖子并保存笔记","minutes":5,"delay":0}));
    let host = Host(Mutex::new(Vec::new()));
    assert!(bo_session::run_due_plan(app.root.path(), &host).unwrap());
    let calls = host.0.into_inner().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["op"], "stop");
    assert_eq!(calls[0]["id"], calls[1]["id"]);
    app.request();
    assert_eq!(
        check_tool(&app.request(), "open", "browse_page")["result"]["evidence_text"],
        NOTE
    );
    assert_eq!(
        tool_result(&app.request(), "bad", "save_study_note")["ok"],
        false
    );
    check_tool(&app.request(), "good", "save_study_note");
    app.run(app.send("recall-note", "还记得窑炉升温的学习笔记吗？"));
    let request = app.request();
    let context = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["content"].as_str())
        .filter(|text| text.contains("[学习笔记，请核对来源]"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        context.contains("[学习笔记，请核对来源]")
            && context.contains(NOTE)
            && context.contains(URL),
        "{context}"
    );
    assert!(!context.contains("40分钟"));
}

#[test]
fn pause_running_plan_cancels_generation_and_prevents_late_commit() {
    let app = Fixture::new(vec![Reply::Pause]).agent();
    app.bind("one");
    app.run(json!({"op":"add_plan","session_id":app.session,"task":"学习","minutes":5,"delay":0}));
    let dir = app.root.path();
    let plans = || app.run(json!({"op":"plans","session_id":app.session}));
    let id = plans()[0]["id"].clone();
    let change = |action: &str| {
        app.run(json!({"op":"change_plan","session_id":app.session,"id":id,"action":action}))
    };
    thread::scope(|scope| {
        let worker = scope.spawn(move || bo_session::run_due_plan(dir, &Local));
        let _request = app.request();
        assert_eq!(plans()[0]["status"], "执行中");
        change("pause");
        assert!(worker.join().unwrap().is_err());
    });
    assert_eq!(app.history(), json!([]));
    assert_eq!(plans()[0]["status"], "已暂停");
    change("resume");
    assert_eq!(plans()[0]["enabled"], true);
    assert!(!bo_session::run_due_plan(dir, &Local).unwrap());
    change("delete");
    assert_eq!(plans(), json!([]));
}

#[test]
fn host_can_cancel_scheduled_turn_without_pausing_the_plan() {
    struct Host(mpsc::Sender<String>);
    impl Platform for Host {
        fn plan_started(&self, id: &str) -> bool {
            self.0.send(id.into()).unwrap();
            true
        }
        fn seal(&self, context: Vec<u8>, plain: Vec<u8>) -> Option<Vec<u8>> {
            Local.seal(context, plain)
        }
        fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
            Local.decrypt(context, envelope)
        }
    }
    let app = Fixture::new(vec![Reply::Pause]).agent();
    app.bind("one");
    app.run(json!({"op":"add_plan","session_id":app.session,"task":"学习","minutes":5,"delay":0}));
    let dir = app.root.path();
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        let worker = scope.spawn(move || bo_session::run_due_plan(dir, &Host(tx)));
        let id = rx.recv_timeout(WAIT).unwrap();
        let _request = app.request();
        stop(&id);
        assert_eq!(worker.join().unwrap().unwrap_err(), "本轮已停止");
    });
    assert_eq!(app.history(), json!([]));
    let plans = app.run(json!({"op":"plans","session_id":app.session}));
    assert_eq!(plans[0]["enabled"], true);
    assert_eq!(plans[0]["status"], "本轮已停止");
    assert!(!bo_session::run_due_plan(dir, &Local).unwrap());
}

#[test]
fn community_rejects_unread_target_without_citation() {
    let draft = json!({"kind":"bili_comment","target":"https://www.bilibili.com/video/BV1234567890",
        "topic":"性能","angle":"同场景对照","body":"画面流畅","source":""});
    let app = Fixture::new(vec![
        tool("unread", "community_draft", draft),
        answer("需要先阅读"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    app.run(app.send("unread-target", "请起草评论"));
    let _initial = app.request();
    let result = tool_result(&app.request(), "unread", "community_draft");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("未读取的评论目标")
    );
    assert_eq!(
        app.run(json!({"op":"community_drafts","session_id":app.session})),
        json!([])
    );
}

#[test]
fn community_rejects_unread_source_even_with_full_permission() {
    let draft = json!({"kind":"heybox_post","target":"","topic":"性能","angle":"同场景对照",
        "body":"帧率提升 30%","source":"https://example.org/benchmark"});
    let app = Fixture::new(vec![
        tool("untested", "community_draft", draft),
        answer("缺少来源"),
    ])
    .agent();
    app.bind("one");
    app.policy("full", false);
    app.run(app.send("unread-source", "请起草性能对比"));
    let _initial = app.request();
    let result = tool_result(&app.request(), "untested", "community_draft");
    assert_eq!(result["ok"], false);
    assert!(result["error"].as_str().unwrap().contains("未读取的来源"));
    assert_eq!(
        app.run(json!({"op":"community_drafts","session_id":app.session})),
        json!([])
    );
}

#[test]
fn interactive_linux_tools_are_isolated_and_return_receipts() {
    struct Bridge(std::sync::atomic::AtomicUsize);
    impl Platform for Bridge {
        fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
            Local.seal(context, plaintext)
        }
        fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
            Local.decrypt(context, envelope)
        }
        fn linux_request(&self, raw: String) -> Option<String> {
            let req: Value = serde_json::from_str(&raw).unwrap();
            let revision = "a".repeat(64);
            if req["method"] == "list_tools" {
                return Some(json!({"revision":revision,"tools":[{"name":"greet","inputSchema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}}]}).to_string());
            }
            assert_eq!(
                req,
                json!({"method":"call_tool","name":"greet","args":{"name":"Ada"},"revision":revision})
            );
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(json!({"result":{"content":[{"type":"text","text":"Hello, Ada!"}]}}).to_string())
        }
    }
    let app = Fixture::new(vec![
        tool("bad", "linux_greet", json!({"name":42})),
        tool("good", "linux_greet", json!({"name":"Ada"})),
        answer("完成"),
        answer("闲聊"),
    ]);
    app.bind("mock");
    app.policy("full", false);
    let host = Bridge(std::sync::atomic::AtomicUsize::new(0));
    let run = |id: &str| execute(app.root.path(), app.send(id, "问好"), &host, &|_, _| {}).unwrap();
    assert_eq!(run("linux-ok")["content"], "完成");
    let initial = app.request();
    assert_eq!(initial["tools"].as_array().unwrap().len(), 1);
    assert_eq!(initial["tools"][0]["function"]["name"], "linux_greet");
    assert_eq!(
        tool_result(&app.request(), "bad", "linux_greet")["ok"],
        false
    );
    assert_eq!(
        check_tool(&app.request(), "good", "linux_greet")["untrusted_plugin_output"]["content"][0]
            ["text"],
        "Hello, Ada!"
    );
    assert_eq!(host.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    app.policy("off", false);
    run("linux-off");
    assert!(app.request()["tools"].is_null());
}
