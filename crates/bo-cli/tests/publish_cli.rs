use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn confirmed_version_only_dispatches_once() {
    exercise_dispatch("bili_comment", false);
}

#[test]
fn lost_receipt_survives_restart_and_blocks_current_version() {
    exercise_dispatch("bili_comment", true);
}

#[test]
fn new_posts_dispatch_the_confirmed_title() {
    for kind in ["qzone_diary", "heybox_post"] {
        exercise_dispatch(kind, false);
    }
}

#[test]
fn qzone_comments_returns_draft_targets_only_for_the_checked_account() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };
    let post = "https://user.qzone.qq.com/789/mood/test-post";
    for (tid, final_account, success) in [
        ("test-post", 123, true),
        ("another-post", 123, false),
        ("test-post", 456, false),
    ] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let worker = thread::spawn(move || {
            for (action, params, data) in [
                ("get_login_info", json!({}), json!({"user_id":123})),
                (
                    "get_qzone_msg_detail",
                    json!({"tid":"test-post","target_uin":"789","pos":20,"num":20}),
                    json!({"tid":tid,"content":"晚霞","comment_num":22,"comments":[
                        {"comment_id":"parent-7","uin":456,"name":"访客","content":"看到啦"},
                        {"comment_id":"bad/id","uin":456,"name":"访客","content":"不可用"}
                    ]}),
                ),
                (
                    "get_login_info",
                    json!({}),
                    json!({"user_id":final_account}),
                ),
            ] {
                let (mut stream, _) = server.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut req = BufReader::new(&mut stream);
                let mut line = String::new();
                req.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), format!("POST /{action} HTTP/1.1"));
                let mut length = 0;
                loop {
                    line.clear();
                    assert!(req.read_line(&mut line).unwrap() > 0);
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = size.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                req.read_exact(&mut body).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), params);
                let body = json!({"status":"ok","retcode":0,"data":data}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let output = Command::new(env!("CARGO_BIN_EXE_orca"))
            .env("ORCA_NAPCAT_TOKEN", "fixture-token")
            .args([
                "qzone-comments",
                "--target",
                post,
                "--napcat",
                &endpoint,
                "--qq-account",
                "123",
                "--offset",
                "20",
            ])
            .output()
            .unwrap();
        worker.join().unwrap();
        assert_eq!(output.status.success(), success, "{output:?}");
        if success {
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                result["comments"][0]["target"],
                format!("{post}?comment_id=parent-7&comment_uin=456")
            );
            assert_eq!(result["comments"][0]["content"], "看到啦");
            assert_eq!(result["comments"].as_array().unwrap().len(), 1);
            assert_eq!(result["omitted"], 1);
            assert_eq!(result["next_offset"], Value::Null);
        } else {
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn napcat_checks_account_and_persists_only_confirmed_comment() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    for (login, parent, reply, expected) in [
        (
            123,
            false,
            Some(json!({"comment_id":"qzone-fixture"})),
            "reported",
        ),
        (123, false, None, "unknown"),
        (456, false, None, "draft"),
        (
            123,
            true,
            Some(
                json!({"comment_id":"qzone-fixture","parent_comment_id":"parent-7","parent_comment_uin":456}),
            ),
            "reported",
        ),
        (
            123,
            true,
            Some(
                json!({"comment_id":"qzone-fixture","parent_comment_id":"other","parent_comment_uin":456}),
            ),
            "unknown",
        ),
        (
            123,
            true,
            Some(
                json!({"comment_id":"qzone-fixture","parent_comment_id":"parent-7","parent_comment_uin":999}),
            ),
            "unknown",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        bo_storage::initialize(dir).unwrap();
        let call = |req: Value| bo_storage::chat::command(dir, &req).unwrap();
        let agent = call(
            json!({"op":"put_session","kind":"agent","title":"空间","persona_id":"default","isolated":true}),
        );
        let sid = agent["id"].as_str().unwrap();
        let target = if parent {
            "https://user.qzone.qq.com/789/mood/test-post?comment_id=parent-7&comment_uin=456"
        } else {
            "https://user.qzone.qq.com/789/mood/test-post"
        };
        let row = call(
            json!({"op":"create_community_draft","session_id":sid,"persona_id":"default",
            "persona_revision":1,"grant_revision":0,"draft":{"kind":"qzone_reply","source":"",
            "target":target,"topic":"晚霞","angle":"色彩","body":"晚霞真美。"}}),
        );
        let id = row["id"].as_str().unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let serve = |action: &str, payload: Value, data: Option<Value>| {
                let (mut socket, _) = server.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut req = BufReader::new(&mut socket);
                let mut line = String::new();
                req.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), format!("POST /{action} HTTP/1.1"));
                let (mut len, mut authorized) = (0, false);
                loop {
                    line.clear();
                    assert!(req.read_line(&mut line).unwrap() > 0);
                    let line = line.trim().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    authorized |= line == "authorization: bearer fixture-token";
                }
                assert!(authorized);
                let mut buf = vec![0; len];
                req.read_exact(&mut buf).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&buf).unwrap(), payload);
                if let Some(data) = data {
                    let body = json!({"status":"ok","retcode":0,"data":data}).to_string();
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            };
            serve("get_login_info", json!({}), Some(json!({"user_id":login})));
            if login == 123 {
                let mut payload =
                    json!({"tid":"test-post","target_uin":"789","content":"晚霞真美。"});
                if parent {
                    payload["comment_id"] = json!("parent-7");
                    payload["comment_uin"] = json!("456");
                }
                serve("comment_qzone", payload, reply);
            }
            server.set_nonblocking(true).unwrap();
            // Keep the listener open so the caller can detect extra requests.
            server
        });
        let result = Command::new(env!("CARGO_BIN_EXE_orca"))
            .env("ORCA_NAPCAT_TOKEN", "fixture-token")
            .args(["publish", "--data"])
            .arg(dir)
            .args([
                "--session",
                sid,
                "--id",
                id,
                "--confirm-version",
                "1",
                "--napcat",
                &endpoint,
                "--qq-account",
                "123",
            ])
            .output()
            .unwrap();
        let server = worker.join().unwrap();
        assert_eq!(
            result.status.success(),
            expected == "reported",
            "{result:?}"
        );
        assert!(server.accept().is_err(), "发生重复或未经授权的请求");
        let rows = call(json!({"op":"community_drafts","session_id":sid}));
        assert_eq!(rows[0]["state"], expected);
        assert_eq!(
            rows[0]["platform_receipt"],
            if expected == "reported" {
                json!("qzone-fixture")
            } else {
                Value::Null
            }
        );
    }
}

fn exercise_dispatch(kind: &str, lose_receipt: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    bo_storage::initialize(dir).unwrap();
    let call = |req: Value| bo_storage::chat::command(dir, &req).unwrap();
    let agent = call(
        json!({"op":"put_session","kind":"agent","title":"评测","persona_id":"default","isolated":true}),
    );
    let sid = agent["id"].as_str().unwrap();
    let target = if kind == "bili_comment" {
        "https://www.bilibili.com/video/BV1234567890"
    } else {
        ""
    };
    let draft = json!({"kind":kind,"target":target,"topic":"画质","angle":"对比帧率","body":"提升 30%","source":"https://example.org/data"});
    let row = call(
        json!({"op":"create_community_draft","session_id":sid,"persona_id":"default","persona_revision":1,"grant_revision":0,"draft":draft}),
    );
    let id = row["id"].as_str().unwrap();
    let adapter = dir.join("test adapter.exe");
    let log = dir.join("requests");
    let src = dir.join("adapter.rs");
    let response = json!({"request_id":format!("{id}:1"),"kind":draft["kind"],"target":draft["target"],"status":"confirmed","receipt":"fixture-17"});
    fs::write(&src,format!(r#"use std::io::Write;
        fn main() {{
            let mut log=std::fs::OpenOptions::new().append(true).create(true).open(std::env::var_os("ORCA_TEST_LOG").unwrap()).unwrap();
            let mut line=String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            log.write_all(line.as_bytes()).unwrap();
            if std::env::var("ORCA_TEST_LOST_RECEIPT").as_deref() == Ok("true") {{
                std::process::exit(17);
            }}
            print!("{{}}",{:?});
        }}"#,response.to_string())).unwrap();
    assert!(
        Command::new("rustc")
            .arg(src)
            .arg("-o")
            .arg(&adapter)
            .status()
            .unwrap()
            .success()
    );
    let invoke = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_orca"))
            .env("ORCA_TEST_LOG", &log)
            .env("ORCA_TEST_LOST_RECEIPT", lose_receipt.to_string())
            .args(["publish", "--data"])
            .arg(dir)
            .args(["--session", sid, "--id", id, "--adapter"])
            .arg(&adapter)
            .args(flags)
            .output()
            .unwrap()
    };
    let preview = invoke(&["--trust"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&preview.stdout).unwrap()["body"],
        draft["body"]
    );
    for flags in [
        vec!["--confirm-version", "1"],
        vec![
            "--trust",
            "--confirm-version",
            "2",
            "--numbers-reviewed-version",
            "2",
        ],
        vec!["--trust", "--confirm-version", "1"],
        vec![
            "--trust",
            "--confirm-version",
            "1",
            "--numbers-reviewed-version",
            "2",
        ],
    ] {
        assert!(!invoke(&flags).status.success());
    }
    assert!(!log.exists());
    let confirmed = [
        "--trust",
        "--confirm-version",
        "1",
        "--numbers-reviewed-version",
        "1",
    ];
    let result = invoke(&confirmed);
    if lose_receipt {
        assert!(!result.status.success());
        let reopened = invoke(&[]);
        assert!(reopened.status.success(), "{reopened:?}");
        let persisted: Value = serde_json::from_slice(&reopened.stdout).unwrap();
        assert_eq!(persisted["state"], "unknown");
        assert!(persisted["platform_receipt"].is_null());
        let version = persisted["version"].as_i64().unwrap().to_string();
        let retry = invoke(&[
            "--trust",
            "--confirm-version",
            &version,
            "--numbers-reviewed-version",
            &version,
        ]);
        assert!(!retry.status.success());
    } else {
        assert!(result.status.success(), "{result:?}");
    }
    assert!(!invoke(&confirmed).status.success());
    let requests = fs::read_to_string(log).unwrap();
    assert_eq!(requests.lines().count(), 1);
    let mut expected = json!({"request_id":format!("{id}:1"),"body":draft["body"],"target":draft["target"],"kind":draft["kind"]});
    if kind != "bili_comment" {
        expected["title"] = draft["topic"].clone();
    }
    assert_eq!(serde_json::from_str::<Value>(&requests).unwrap(), expected);
    let list = call(json!({"op":"community_drafts","session_id":sid}));
    if lose_receipt {
        assert!(list[0]["platform_receipt"].is_null());
        assert_eq!(list[0]["state"], "unknown");
    } else {
        assert_eq!(list[0]["platform_receipt"], "fixture-17");
        assert_eq!(list[0]["state"], "reported");
    }
}
