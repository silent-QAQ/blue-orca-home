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
    let app = Fixture::new(vec![answer("未投递的候选"), answer("确认后入史")]);
    app.bind("mock");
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
        send(
            &mut ws,
            json!({"post_type":"message","self_id":1,"message_type":"group","message_id":n,
            "group_id":3,"user_id":2,"message":[{"type":"at","data":{"qq":"1"}},{"type":"text","data":{"text":text}}]}),
        );
        let outgoing = read(&mut ws);
        assert_eq!(outgoing["action"], "send_group_msg");
        let prompt = app.request()["messages"].to_string();
        assert_eq!(prompt.matches(text).count(), 1);
        assert!(!prompt.contains("未投递的候选"));
        assert_eq!(history().as_array().unwrap().len(), n);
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
    assert_eq!(rows[2]["text"], "确认后入史");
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
                tx.send(request).unwrap();
                let (mime, body, paused) = match replies.next() {
                    Some(Reply::RateLimited) => {
                        write!(socket,"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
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
