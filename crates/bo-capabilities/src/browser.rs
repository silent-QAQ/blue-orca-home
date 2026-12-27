//! Ephemeral Chromium. Only the local CONNECT gateway resolves external hosts.
use crate::net;
#[cfg(any(windows, target_os = "linux"))]
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
#[cfg(any(windows, target_os = "linux"))]
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    task::JoinSet,
    time::{sleep, timeout},
};
#[cfg(any(windows, target_os = "linux"))]
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

static SLOT: Semaphore = Semaphore::const_new(1);
const FAILED: &str = "未能读取动态页，请检查浏览器、网络或站点访问限制";

fn https(input: &str) -> Result<reqwest::Url, String> {
    let url = net::public_url(input)?;
    if url.scheme() != "https" || url.port().is_some() {
        return Err("动态浏览仅支持公网 HTTPS 默认端口".into());
    }
    Ok(url)
}

async fn tunnel(mut client: TcpStream) -> Option<()> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 8192 {
            return None;
        }
        header.push(client.read_u8().await.ok()?);
    }
    let authority = std::str::from_utf8(&header)
        .ok()?
        .lines()
        .next()?
        .strip_prefix("CONNECT ")?
        .strip_suffix(" HTTP/1.1")?;
    let host = authority.strip_suffix(":443")?;
    let url = https(&format!("https://{authority}/")).ok()?;
    if url.host_str()? != host {
        return None;
    }
    let addresses: Vec<_> = tokio::net::lookup_host((host.trim_matches(['[', ']']), 443))
        .await
        .ok()?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|a| !net::public(a.ip())) {
        return None;
    }
    let mut server = TcpStream::connect(addresses.as_slice()).await.ok()?;
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .ok()?;
    tokio::io::copy_bidirectional(&mut client, &mut server)
        .await
        .ok()?;
    Some(())
}

async fn gateway(listener: TcpListener) -> Result<Value, String> {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _=tasks.join_next(), if !tasks.is_empty()=>{},
            incoming=listener.accept(), if tasks.len()<48=>{
                let (client,_)=incoming.map_err(|_|FAILED)?;
                tasks.spawn(tunnel(client));
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
mod desktop {
    use super::*;
    fn executable() -> Option<PathBuf> {
        let mut paths = Vec::new();
        if let Some(path) = std::env::var_os("BLUE_ORCA_BROWSER").map(PathBuf::from) {
            return (path.is_absolute() && path.is_file()).then_some(path);
        }
        if let Ok(exe) = std::env::current_exe() {
            paths.push(exe.with_file_name("browser").join(if cfg!(windows) {
                "chrome.exe"
            } else {
                "chrome"
            }));
        }
        #[cfg(windows)]
        for root in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
        {
            for app in [
                "Microsoft/Edge/Application/msedge.exe",
                "Google/Chrome/Application/chrome.exe",
            ] {
                paths.push(PathBuf::from(&root).join(app));
            }
        }
        #[cfg(target_os = "linux")]
        paths.extend(
            [
                "/usr/bin/chromium",
                "/usr/bin/chromium-browser",
                "/usr/bin/google-chrome",
            ]
            .map(PathBuf::from),
        );
        paths.into_iter().find(|p| p.is_file())
    }

    struct Browser {
        child: Child,
        profile: tempfile::TempDir,
    }
    impl Drop for Browser {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    impl Browser {
        fn start(port: u16) -> Result<Self, String> {
            let exe = executable().ok_or(
                "请安装 Edge、Chrome 或 Chromium，或将完整 Chromium 放入程序旁的 browser 目录",
            )?;
            let profile = tempfile::tempdir().map_err(|_| "无法创建临时浏览器目录")?;
            let mut cmd = Command::new(exe);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
                // Keep Edge from handing off to an unowned compatibility process.
                cmd.arg("--edge-skip-compat-layer-relaunch");
            }
            let child = cmd
                .arg(format!("--user-data-dir={}", profile.path().display()))
                .arg(format!("--proxy-server=http://127.0.0.1:{port}"))
                .args([
                    "--headless=new",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--disable-background-networking",
                    "--disable-extensions",
                    "--disable-sync",
                    "--disable-quic",
                    "--proxy-bypass-list=<-loopback>",
                    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                    "--remote-debugging-port=0",
                    "--mute-audio",
                    "--blink-settings=imagesEnabled=false",
                    "about:blank",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "无法启动无头浏览器")?;
            Ok(Self { child, profile })
        }
    }
    struct Driver {
        socket: WebSocketStream<TcpStream>,
        session: Option<String>,
        id: u64,
    }
    impl Driver {
        async fn connect(browser: &mut Browser) -> Result<Self, String> {
            let file = browser.profile.path().join("DevToolsActivePort");
            loop {
                if let Some(status) = browser.child.try_wait().map_err(|_| FAILED)? {
                    return Err(format!("浏览器意外退出：{status}"));
                }
                if let Ok(text) = std::fs::read_to_string(&file) {
                    let mut lines = text.lines();
                    if let (Some(port), Some(path)) = (
                        lines.next().and_then(|p| p.parse::<u16>().ok()),
                        lines.next(),
                    ) {
                        let stream = TcpStream::connect(("127.0.0.1", port))
                            .await
                            .map_err(|_| FAILED)?;
                        let (socket, _) = tokio_tungstenite::client_async(
                            format!("ws://127.0.0.1:{port}{path}"),
                            stream,
                        )
                        .await
                        .map_err(|_| FAILED)?;
                        return Ok(Self {
                            socket,
                            session: None,
                            id: 0,
                        });
                    }
                }
                sleep(Duration::from_millis(60)).await;
            }
        }
        async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.id += 1;
            let mut req = json!({"id":self.id,"method":method,"params":params});
            if let Some(session) = &self.session {
                req["sessionId"] = json!(session)
            }
            self.socket
                .send(Message::Text(req.to_string().into()))
                .await
                .map_err(|_| FAILED)?;
            while let Some(msg) = self.socket.next().await {
                if let Message::Text(data) = msg.map_err(|_| FAILED)? {
                    let mut res: Value = serde_json::from_str(&data).map_err(|_| FAILED)?;
                    if res["id"] == self.id {
                        return res
                            .get_mut("result")
                            .map(Value::take)
                            .ok_or_else(|| FAILED.into());
                    }
                }
            }
            Err(FAILED.into())
        }
        async fn read(&mut self, url: &str) -> Result<Value, String> {
            self.call("Browser.setDownloadBehavior", json!({"behavior":"deny"}))
                .await?;
            let target = self
                .call("Target.createTarget", json!({"url":"about:blank"}))
                .await?;
            let attached = self
                .call(
                    "Target.attachToTarget",
                    json!({"targetId":target["targetId"],"flatten":true}),
                )
                .await?;
            self.session = Some(attached["sessionId"].as_str().ok_or(FAILED)?.to_owned());
            let nav = self.call("Page.navigate", json!({"url":url})).await?;
            if nav.get("errorText").is_some() {
                return Err(FAILED.into());
            }
            for _ in 0..40 {
                sleep(Duration::from_millis(250)).await;
                let state=self.call("Runtime.evaluate",json!({"expression":"location.href !== 'about:blank' && document.readyState !== 'loading'"})).await?;
                if state["result"]["value"] == true {
                    break;
                }
            }
            for step in 0..3 {
                sleep(Duration::from_millis(850)).await;
                if step < 2 {
                    self.call(
                        "Runtime.evaluate",
                        json!({"expression":"window.scrollBy(0, innerHeight * 0.85)"}),
                    )
                    .await?;
                }
            }
            // The player can shift the lazy comment mount after initial layout.
            // Recheck its viewport position until a thread appears (at most 3s of sleeps).
            for attempt in 0..5 {
                let visible = self
                    .call("Runtime.evaluate", json!({"expression":PREPARE_VIDEO}))
                    .await?;
                if visible["result"]["value"] == true || attempt == 4 {
                    break;
                }
                sleep(Duration::from_millis(600)).await;
            }
            // A hydrated page can briefly clear server-rendered content. Retry
            // only empty snapshots in the same tab, without another navigation.
            let mut retries = 4;
            loop {
                let reply = self
                    .call(
                        "Runtime.evaluate",
                        json!({"expression":SNAPSHOT,"returnByValue":true}),
                    )
                    .await?;
                let page = &reply["result"]["value"];

                if retries == 0 || page["text"].as_str() != Some("") {
                    return Ok(page.clone());
                }
                retries -= 1;
                sleep(Duration::from_millis(500)).await;
            }
        }
    }

    pub(super) async fn render(url: &str, port: u16) -> Result<Value, String> {
        let mut browser = Browser::start(port)?;
        let mut driver = Driver::connect(&mut browser).await?;
        let result = driver.read(url).await;
        driver.session = None;
        let _ = driver.call("Browser.close", json!({})).await;
        result
    }
}

const SNAPSHOT: &str = include_str!("snapshot.js");
const PREPARE_VIDEO: &str = include_str!("prepare_video.js");

fn checked(mut page: Value) -> Result<Value, String> {
    let final_url = page["url"].as_str().ok_or(FAILED)?;
    https(final_url)?;
    if page["text"].as_str().unwrap_or_default().is_empty() {
        if page["detail_kind"] == "heybox_comment" {
            return Err(
                "小黑盒详情页未提取到作者正文或可见评论，请勿依据列表标题起草评论。".into(),
            );
        }
        return Err("页面没有可读取的正文".into());
    }
    if let Some(links) = page["links"].as_array_mut() {
        links.retain(|l| l["url"].as_str().is_some_and(|url| https(url).is_ok()))
    }
    if page.to_string().len() > 65536 {
        return Err("网页结果过长".into());
    }
    Ok(page)
}

pub trait WebView: Send + Sync {
    fn browser_request(&self, request: String) -> Option<String>;
}

fn discourse_static(url: &reqwest::Url, html: &str) -> Option<Value> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let select = |s| Selector::parse(s).ok();
    let generator = select("meta[name=generator]")?;
    if !doc
        .select(&generator)
        .filter_map(|e| e.value().attr("content"))
        .any(|s| {
            s.split_whitespace()
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("discourse"))
        })
    {
        return None;
    }
    let text = |node: scraper::ElementRef<'_>, max| {
        node.text()
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(max)
            .collect::<String>()
    };
    let title = doc
        .select(&select("title")?)
        .next()
        .map(|node| text(node, 200))
        .unwrap_or_default();
    if url.path().starts_with("/t/") {
        let first = select("#post_1.crawler-post .post[itemprop=text]")?;
        let mut nodes = doc.select(&first);
        let body = text(nodes.next()?, 4001);
        if body.is_empty() || nodes.next().is_some() {
            return None;
        }
        let truncated = body.chars().count() > 4000;
        let body: String = body.chars().take(4000).collect();
        return Some(
            json!({"url":url.as_str(),"title":title,"text":body,"evidence_text":body,
            "links":[],"truncated":truncated,"reading_scope":"仅使用论坛公开静态首帖正文，不包含回复。"}),
        );
    }
    let topics = select(".topic-list .topic-list-item a.raw-topic-link")?;
    let mut seen = std::collections::HashSet::new();
    let links: Vec<_> = doc
        .select(&topics)
        .take(200)
        .filter_map(|node| {
            let target = url.join(node.value().attr("href")?).ok()?;
            let label = text(node, 100);
            if target.origin() != url.origin()
                || !target.path().starts_with("/t/")
                || label.is_empty()
                || https(target.as_str()).is_err()
                || !seen.insert(target.clone())
            {
                return None;
            }
            Some(json!({"url":target.as_str(),"title":label,"video":false,"kind":""}))
        })
        .take(20)
        .collect();
    if links.is_empty() {
        return None;
    }
    let body = links
        .iter()
        .filter_map(|item| item["title"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Some(
        json!({"url":url.as_str(),"title":title,"text":body,"evidence_text":"","links":links,
        "truncated":false,"reading_scope":"论坛静态主题列表仅供导航，不作为引用依据。"}),
    )
}

async fn bridged(bridge: &dyn WebView, url: &str, port: u16) -> Result<Value, String> {
    struct Guard<'a>(&'a dyn WebView, String);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0
                .browser_request(json!({"op":"stop","id":self.1}).to_string());
        }
    }
    let guard = Guard(bridge, uuid::Uuid::new_v4().to_string());
    let mut request = json!({"op":"start","id":guard.1,"url":url,"port":port,"script":SNAPSHOT,
            "prepare_video":PREPARE_VIDEO})
    .to_string();
    loop {
        if let Some(raw) = bridge.browser_request(request) {
            if raw.len() > 65536 {
                return Err(FAILED.into());
            }
            let page: Value = serde_json::from_str(&raw).map_err(|_| FAILED)?;
            if page["error"] == "unsupported" {
                return Err("系统 WebView 不支持安全代理，请更新系统 WebView".into());
            }
            return Ok(page);
        }
        sleep(Duration::from_millis(120)).await;
        request = json!({"op":"poll","id":guard.1}).to_string();
    }
}

pub async fn browse(input: &str, bridge: Option<&dyn WebView>) -> Result<Value, String> {
    let url = https(input)?;
    let _permit = SLOT
        .try_acquire()
        .map_err(|_| "浏览器正在使用中，请稍后再试")?;
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|_| FAILED)?;
    let port = listener.local_addr().map_err(|_| FAILED)?.port();
    let run = async {
        if let Some(bridge) = bridge {
            return bridged(bridge, url.as_str(), port).await;
        }
        #[cfg(any(windows, target_os = "linux"))]
        return desktop::render(url.as_str(), port).await;
        #[cfg(target_os = "android")]
        Err(FAILED.into())
    };
    let page = tokio::select! {
        result=gateway(listener)=>result,
        result=timeout(Duration::from_secs(30),run)=>checked(result.map_err(|_|"浏览超时，已关闭浏览器")??),
    }?;
    let no_links = page["links"].as_array().is_none_or(Vec::is_empty);
    let no_evidence = page["evidence_text"].as_str().is_none_or(str::is_empty);
    // Try the current public page only. Never fall back from a verification or login prompt.
    if bridge.is_some()
        && no_evidence
        && page["forum_kind"] == "discourse"
        && page["login_required"] != true
        && page["verification_required"] != true
        && let Ok(final_url) = https(page["url"].as_str().unwrap_or_default())
        && (no_links || final_url.path().starts_with("/t/"))
        && let Ok(raw) = net::static_forum_page(final_url.clone()).await
        && let Some(recovered) = discourse_static(&final_url, &crate::web::decode(&raw))
    {
        return checked(recovered);
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_forum_uses_only_same_site_topics_and_first_post() {
        let generator = r#"<meta name="generator" content="Discourse 4">"#;
        let list = format!(
            r#"{generator}<div class="topic-list"><div class="topic-list-item">
            <a class="raw-topic-link" href="/t/topic/1">Topic title</a>
            <a class="raw-topic-link" href="https://example.net/t/other/2">Other site</a>
            <a class="raw-topic-link" href="/about">Not a thread</a>
            </div></div>"#
        );
        let home = https("https://example.org/latest").unwrap();
        let page = discourse_static(&home, &list).unwrap();
        assert_eq!(page["links"].as_array().unwrap().len(), 1);
        assert_eq!(page["evidence_text"], "");
        let topic = https("https://example.org/t/topic/1").unwrap();
        let posts = format!(
            r#"{generator}<div class="crawler-post" id="post_1">
            <div class="post" itemprop="text">First post</div></div>
            <div class="crawler-post" id="post_2"><div class="post" itemprop="text">Reply</div></div>"#
        );
        assert_eq!(
            discourse_static(&topic, &posts).unwrap()["evidence_text"],
            "First post"
        );
        assert!(discourse_static(&topic, &posts.replace("post_1", "post_3")).is_none());
        assert!(discourse_static(&topic, &posts.replace(generator, "")).is_none());
    }
    #[tokio::test]
    async fn cancelling_mobile_render_stops_the_same_request() {
        #[derive(Default)]
        struct Fake(std::sync::Mutex<Vec<Value>>);
        impl WebView for Fake {
            fn browser_request(&self, request: String) -> Option<String> {
                self.0
                    .lock()
                    .unwrap()
                    .push(serde_json::from_str(&request).unwrap());
                None
            }
        }
        let fake = Fake::default();
        assert!(
            timeout(
                Duration::from_millis(10),
                bridged(&fake, "https://example.org/", 12345)
            )
            .await
            .is_err()
        );
        let calls = fake.0.lock().unwrap();
        assert_eq!(calls[0]["op"], "start");
        assert_eq!(calls[1]["op"], "stop");
        assert_eq!(calls[0]["id"], calls[1]["id"]);
    }
    #[test]
    fn rejects_non_public_navigation() {
        for url in [
            "http://example.org",
            "https://localhost/",
            "https://127.1/",
            "https://[::1]/",
            "https://example.org:8443/",
            "file:///etc/hosts",
        ] {
            assert!(https(url).is_err(), "{url}");
        }
    }
    #[tokio::test]
    #[ignore = "requires installed Chromium and internet"]
    async fn live_read_bilibili() {
        let url = "https://www.bilibili.com/";
        let page = browse(url, None).await.unwrap();
        let links = page["links"].as_array().unwrap();
        println!("{url}: {} {} links", page["title"], links.len());
        let mut descriptions = 0;
        let mut opinions = 0;
        for link in links
            .iter()
            .filter(|l| l["kind"] == "bili_comment")
            .filter_map(|l| l["url"].as_str())
            .take(3)
        {
            let detail = browse(link, None).await.unwrap();
            let text = detail["text"].as_str().unwrap();
            let comments = detail["viewer_comments"].as_array().expect("video detail");
            let description = text
                .split_once("\n【视频简介】")
                .map_or("", |(_, d)| d.trim());
            println!(
                "video: title={} description={} comments={} status={}",
                text.starts_with("【视频标题】"),
                description.chars().count(),
                comments.len(),
                detail["comment_status"]
            );
            assert!(text.starts_with("【视频标题】"));
            assert!(comments.len() <= 8);
            if !matches!(description, "" | "-" | "暂无简介") {
                descriptions += 1;
            }
            opinions += comments.len();
        }
        assert!(descriptions > 0, "no video description extracted");
        assert!(opinions > 0, "no visible comments extracted");
    }

    #[test]
    fn empty_heybox_detail_is_not_a_read_post() {
        let page = json!({"url":"https://www.xiaoheihe.cn/app/bbs/link/123",
            "detail_kind":"heybox_comment", "text":"", "evidence_text":"", "viewer_comments":[]});
        let error = checked(page).unwrap_err();
        assert!(error.contains("小黑盒详情页未提取到作者正文"));
        assert!(!error.contains("登录"));
    }

    #[tokio::test]
    #[ignore = "requires installed Chromium and internet"]
    async fn live_read_qzone_entry() {
        let page = browse("https://i.qq.com/", None).await.unwrap();
        println!(
            "title={} scope={} login={}",
            page["title"], page["reading_scope"], page["login_required"]
        );
        assert_eq!(page["evidence_text"], "");
        assert_eq!(page["login_required"], true);
    }

    #[tokio::test]
    #[ignore = "requires installed Chromium and internet"]
    async fn live_read_heybox() {
        let page = browse("https://www.xiaoheihe.cn/app/bbs/", None)
            .await
            .unwrap();
        let links = page["links"].as_array().unwrap();
        let posts: Vec<_> = links
            .iter()
            .filter(|l| l["kind"] == "heybox_comment")
            .filter_map(|l| l["url"].as_str())
            .collect();
        println!("public posts={}", posts.len());
        assert!(!posts.is_empty(), "missing public post");
        assert_eq!(page["evidence_text"], "");
        let mut readable = 0;
        for url in posts.iter().take(3) {
            let requested = https(url).unwrap();
            println!(
                "query fields={} fragment={}",
                requested.query_pairs().count(),
                requested.fragment().is_some()
            );
            let detail = match browse(url, None).await {
                Ok(page) => page,
                Err(error) => {
                    println!("detail failed: {error}");
                    continue;
                }
            };
            assert_ne!(
                detail["verification_required"], true,
                "Heybox verification required; stopped before reading further posts"
            );
            assert_eq!(detail["detail_kind"], "heybox_comment");
            let reached = https(detail["url"].as_str().unwrap()).unwrap();
            assert_eq!(
                requested.path().trim_end_matches('/'),
                reached.path().trim_end_matches('/')
            );
            let body = detail["evidence_text"].as_str().unwrap().trim();
            println!(
                "author chars={} status={}",
                body.chars().count(),
                detail["comment_status"]
            );
            if !body.is_empty() {
                readable += 1;
            }
        }
        assert_eq!(readable, posts.len().min(3), "missing author text");
    }

    #[tokio::test]
    #[ignore = "requires installed Chromium and internet"]
    async fn live_read_forum() {
        let url = "https://users.rust-lang.org/latest";
        let pattern = "/t/";
        let page = browse(url, None).await.unwrap();
        assert_eq!(
            page["evidence_text"], "",
            "topic list is not author evidence"
        );
        let links = page["links"].as_array().unwrap();
        println!("{url}: {} {} links", page["title"], links.len());
        let link = links
            .iter()
            .find_map(|l| l["url"].as_str().filter(|u| u.contains(pattern)))
            .expect("missing detail link");
        let detail = browse(link, None).await.unwrap();
        println!(
            "detail: {} chars",
            detail["text"].as_str().unwrap().chars().count()
        );
        let evidence = detail["evidence_text"]
            .as_str()
            .expect("Discourse author evidence field");
        assert!(!evidence.trim().is_empty(), "missing visible first post");
        assert_eq!(detail["text"], evidence);
    }
}
