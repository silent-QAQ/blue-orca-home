use bo_storage::chat::PublishOutcome;
use reqwest::{
    Client, Response, Url,
    header::{self, HeaderValue},
};
use serde_json::Value;
use std::{io, time::Duration};

#[derive(Debug, PartialEq, Eq)]
enum Video {
    Bv(String),
    Av(u64),
}

fn video(kind: Option<&str>, raw: Option<&str>) -> io::Result<Video> {
    let invalid = || io::Error::other("B 站发布仅接受 bilibili.com 的视频详情链接");
    if kind != Some("bili_comment") {
        return Err(invalid());
    }
    let url = Url::parse(raw.ok_or_else(invalid)?).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("www.bilibili.com" | "m.bilibili.com" | "bilibili.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(invalid());
    }
    let path = url.path().strip_prefix("/video/").ok_or_else(invalid)?;
    let id = path.strip_suffix('/').unwrap_or(path);
    if id.starts_with("BV") && id.len() == 12 && id.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(Video::Bv(id.to_owned()));
    }
    if let Some(aid) = id.strip_prefix("av")
        && !aid.is_empty()
        && aid.bytes().all(|c| c.is_ascii_digit())
        && let Ok(aid) = aid.parse::<u64>()
        && aid > 0
    {
        return Ok(Video::Av(aid));
    }
    Err(invalid())
}

pub struct Publisher {
    client: Client,
    api: Url,
    account: u64,
    video: Video,
    cookie: HeaderValue,
    csrf: String,
}

impl Publisher {
    pub fn connect(account: u64, kind: Option<&str>, raw: Option<&str>) -> io::Result<Self> {
        let cookie = std::env::var("ORCA_BILI_COOKIE")
            .map_err(|_| io::Error::other("请通过 ORCA_BILI_COOKIE 提供 B 站会话 Cookie"))?;
        Self::new(account, video(kind, raw)?, &cookie)
    }

    fn new(account: u64, video: Video, cookie: &str) -> io::Result<Self> {
        let invalid = || io::Error::other("B 站 UID 或会话 Cookie 无效，需要 SESSDATA 和 bili_jct");
        if account == 0 || cookie.len() > 8192 {
            return Err(invalid());
        }
        let mut session = None;
        let mut csrf = None;
        for (name, value) in cookie
            .split(';')
            .filter_map(|part| part.trim().split_once('='))
        {
            match name {
                "SESSDATA"
                    if session.is_none()
                        && !value.is_empty()
                        && value.bytes().all(|c| c.is_ascii_graphic()) =>
                {
                    session = Some(value)
                }
                "bili_jct"
                    if csrf.is_none()
                        && value.len() == 32
                        && value.bytes().all(|c| c.is_ascii_hexdigit()) =>
                {
                    csrf = Some(value)
                }
                "SESSDATA" | "bili_jct" => return Err(invalid()),
                _ => {}
            }
        }
        let (session, csrf) = (session.ok_or_else(invalid)?, csrf.ok_or_else(invalid)?);
        let mut cookie = HeaderValue::from_str(&format!("SESSDATA={session}; bili_jct={csrf}"))
            .map_err(|_| invalid())?;
        cookie.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .user_agent("BlueOrcaHome/0.1")
            .build()
            .map_err(|_| io::Error::other("无法初始化 B 站发布客户端"))?;
        Ok(Self {
            client,
            account,
            video,
            cookie,
            csrf: csrf.into(),
            api: Url::parse("https://api.bilibili.com/").expect("fixed Bilibili origin"),
        })
    }

    async fn data(response: Response) -> Option<Value> {
        if !response.status().is_success() {
            return None;
        }
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > 512 * 1024 - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        let payload: Value = serde_json::from_slice(&bytes).ok()?;
        (payload["code"].as_i64() == Some(0)).then(|| payload["data"].clone())
    }

    async fn prepare(&self) -> Option<(u64, String)> {
        let login = self
            .client
            .get(self.api.join("x/web-interface/nav").ok()?)
            .header(header::COOKIE, self.cookie.clone())
            .send()
            .await
            .ok()?;
        let data = Self::data(login).await?;
        if data["isLogin"] != true || data["mid"].as_u64() != Some(self.account) {
            return None;
        }
        let mut url = self.api.join("x/web-interface/view").ok()?;
        let (key, id) = match &self.video {
            Video::Bv(id) => ("bvid", id.clone()),
            Video::Av(id) => ("aid", id.to_string()),
        };
        url.query_pairs_mut().append_pair(key, &id);
        let info = Self::data(self.client.get(url).send().await.ok()?).await?;
        let aid = info["aid"].as_u64().filter(|id| *id != 0)?;
        let bvid = info["bvid"].as_str()?;
        if video(
            Some("bili_comment"),
            Some(&format!("https://www.bilibili.com/video/{bvid}")),
        )
        .ok()
            != Some(Video::Bv(bvid.into()))
            || matches!(&self.video, Video::Bv(expected) if expected != bvid)
            || matches!(self.video, Video::Av(expected) if expected != aid)
        {
            return None;
        }
        Some((aid, bvid.into()))
    }

    pub async fn send(self, kind: &str, target: &str, body: &str) -> PublishOutcome {
        use PublishOutcome::*;
        if video(Some(kind), Some(target)).ok().as_ref() != Some(&self.video) {
            return Rejected;
        }
        let Some((aid, bvid)) = self.prepare().await else {
            eprintln!("无法核对 B 站登录账号或视频，未发送评论");
            return Rejected;
        };
        let Ok(url) = self.api.join("x/v2/reply/add") else {
            return Rejected;
        };
        let fields = [
            ("oid", aid.to_string()),
            ("type", "1".into()),
            ("message", body.into()),
            ("csrf", self.csrf.clone()),
        ];
        let Ok(response) = self
            .client
            .post(url)
            .header(header::COOKIE, self.cookie.clone())
            .header(header::ORIGIN, "https://www.bilibili.com")
            .header(
                header::REFERER,
                format!("https://www.bilibili.com/video/{bvid}/"),
            )
            .form(&fields)
            .send()
            .await
        else {
            return Unknown;
        };
        let Some(data) = Self::data(response).await else {
            return Unknown;
        };
        match data["rpid"].as_u64() {
            Some(id) if id > 0 => Confirmed(id.to_string()),
            _ => Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    const TARGET: &str = "https://www.bilibili.com/video/BV1234567890/?p=1";
    const COOKIE: &str = "SESSDATA=fixture; bili_jct=0123456789abcdef0123456789abcdef";

    #[test]
    fn video_target_rejects_other_hosts_and_paths() {
        for target in [
            "https://www.bilibili.com.example.org/video/BV1234567890",
            "https://www.bilibili.com/video/BV1234567890/extra",
            "https://www.bilibili.com/video/av0",
        ] {
            assert!(video(Some("bili_comment"), Some(target)).is_err());
        }
        assert_eq!(
            video(
                Some("bili_comment"),
                Some("https://m.bilibili.com/video/av123")
            )
            .unwrap(),
            Video::Av(123)
        );
        assert!(Publisher::new(123, Video::Av(1), &format!("{COOKIE}; SESSDATA=another")).is_err());
    }

    #[tokio::test]
    async fn verifies_account_and_video_before_posting_and_requires_receipt() {
        use PublishOutcome::*;
        for (mid, returned_bvid, receipt, expected) in [
            (
                123,
                "BV1234567890",
                json!({"rpid":77}),
                Confirmed("77".into()),
            ),
            (123, "BV1234567890", json!({}), Unknown),
            (123, "BV1234567890", Value::Null, Unknown),
            (123, "BV0000000000", Value::Null, Rejected),
            (456, "", Value::Null, Rejected),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut publisher = Publisher::new(
                123,
                video(Some("bili_comment"), Some(TARGET)).unwrap(),
                COOKIE,
            )
            .unwrap();
            publisher.api =
                Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
            let worker = thread::spawn(move || {
                listener.set_nonblocking(true).unwrap();
                let serve = |line: &str, data: Value, authenticated: bool| {
                    let deadline = std::time::Instant::now() + Duration::from_secs(4);
                    let (mut socket, _) = loop {
                        match listener.accept() {
                            Ok(socket) => break socket,
                            Err(e)
                                if e.kind() == io::ErrorKind::WouldBlock
                                    && std::time::Instant::now() < deadline =>
                            {
                                thread::sleep(Duration::from_millis(5))
                            }
                            Err(e) => panic!("missing request {line}: {e}"),
                        }
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let mut request = BufReader::new(&mut socket);
                    let mut header = String::new();
                    request.read_line(&mut header).unwrap();
                    assert_eq!(header.trim(), format!("{line} HTTP/1.1"));
                    let mut size = 0;
                    let mut cookie = None;
                    loop {
                        header.clear();
                        assert_ne!(request.read_line(&mut header).unwrap(), 0);
                        if header.trim().is_empty() {
                            break;
                        }
                        let (key, value) = header.split_once(':').unwrap();
                        if key.eq_ignore_ascii_case("cookie") {
                            cookie = Some(value.trim().to_owned());
                        }
                        if key.eq_ignore_ascii_case("content-length") {
                            size = value.trim().parse().unwrap();
                        }
                    }
                    assert_eq!(cookie.as_deref(), authenticated.then_some(COOKIE));
                    let mut body = vec![0; size];
                    request.read_exact(&mut body).unwrap();
                    if line.starts_with("POST") {
                        let url = Url::parse(&format!(
                            "https://example.org/?{}",
                            String::from_utf8(body).unwrap()
                        ))
                        .unwrap();
                        let fields: std::collections::HashMap<_, _> =
                            url.query_pairs().into_owned().collect();
                        assert_eq!(fields.get("oid").map(String::as_str), Some("42"));
                        assert_eq!(fields.get("type").map(String::as_str), Some("1"));
                        assert_eq!(fields.get("message").map(String::as_str), Some("测试评论"));
                        assert_eq!(
                            fields.get("csrf").map(String::as_str),
                            Some("0123456789abcdef0123456789abcdef")
                        );
                    }
                    if !data.is_null() {
                        let body = json!({"code":0,"data":data}).to_string();
                        write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                    }
                };
                serve(
                    "GET /x/web-interface/nav",
                    json!({"isLogin":true,"mid":mid}),
                    true,
                );
                if mid == 123 {
                    serve(
                        "GET /x/web-interface/view?bvid=BV1234567890",
                        json!({"bvid":returned_bvid,"aid":42}),
                        false,
                    );
                    if returned_bvid == "BV1234567890" {
                        serve("POST /x/v2/reply/add", receipt, true);
                    }
                }
                listener
            });
            assert_eq!(
                publisher.send("bili_comment", TARGET, "测试评论").await,
                expected
            );
            assert!(worker.join().unwrap().accept().is_err(), "unexpected retry");
        }
    }
}
