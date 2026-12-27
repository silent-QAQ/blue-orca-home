use bo_storage::chat::PublishOutcome;
use reqwest::{Client, Url, redirect::Policy};
use serde_json::{Value, json};
use std::{io, net::IpAddr, time::Duration};

#[derive(PartialEq, Eq)]
pub struct Target {
    owner: String,
    tid: String,
    parent: Option<(String, String)>,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn qq_number(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_digit())
        && value
            .parse::<u64>()
            .is_ok_and(|v| v <= 9_007_199_254_740_991)
}

impl Target {
    pub(crate) fn require_post(self) -> io::Result<Self> {
        if self.parent.is_some() {
            return Err(io::Error::other("读取评论请使用不带评论参数的说说链接"));
        }
        Ok(self)
    }

    pub fn parse(kind: Option<&str>, raw: Option<&str>) -> io::Result<Self> {
        let invalid = || {
            io::Error::other(
                "NapCat 投递仅接受 QQ 空间说说链接；回复须同时提供 comment_id 和 comment_uin",
            )
        };
        if kind != Some("qzone_reply") {
            return Err(invalid());
        }
        let url = Url::parse(raw.ok_or_else(invalid)?).map_err(|_| invalid())?;
        if url.scheme() != "https"
            || url.host_str() != Some("user.qzone.qq.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        let path = url.path().strip_suffix('/').unwrap_or(url.path());
        let parts: Vec<_> = path.split('/').collect();
        let mut comment_id = None;
        let mut comment_uin = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "comment_id" if comment_id.is_none() && identifier(&value) => {
                    comment_id = Some(value.into_owned())
                }
                "comment_uin" if comment_uin.is_none() && qq_number(&value) => {
                    comment_uin = Some(value.into_owned())
                }
                _ => return Err(invalid()),
            }
        }
        let parent = match (comment_id, comment_uin) {
            (None, None) if url.query().is_none() => None,
            (Some(id), Some(uin)) => Some((id, uin)),
            _ => return Err(invalid()),
        };
        match parts.as_slice() {
            ["", owner, "mood", tid] if qq_number(owner) && identifier(tid) => Ok(Self {
                owner: (*owner).into(),
                tid: (*tid).into(),
                parent,
            }),
            _ => Err(invalid()),
        }
    }
}

#[test]
fn parent_target_requires_unambiguous_identifiers() {
    let parse = |query: &str| {
        Target::parse(
            Some("qzone_reply"),
            Some(&format!("https://user.qzone.qq.com/789/mood/post?{query}")),
        )
    };
    assert!(parse("comment_id=0&comment_uin=123").is_ok());
    for query in [
        "",
        "comment_id=0",
        "comment_uin=123",
        "comment_id=0&comment_uin=0123",
        "comment_id=0&comment_id=1&comment_uin=123",
        "comment_id=%2f&comment_uin=123",
        "comment_id=0&comment_uin=123&reply_uin=456",
    ] {
        assert!(parse(query).is_err(), "{query}");
    }
}

pub struct Publisher {
    connection: Connection,
    target: Target,
}

pub(crate) struct Connection {
    client: Client,
    base: Url,
    token: reqwest::header::HeaderValue,
    account: String,
}

impl Connection {
    pub(crate) fn connect(raw: &str, account: &str) -> io::Result<Self> {
        let invalid =
            || io::Error::other("NapCat 地址须为本机 HTTP 根地址，例如 http://127.0.0.1:3000");
        let base = Url::parse(raw).map_err(|_| invalid())?;
        if base.scheme() != "http"
            || !base.host_str().is_some_and(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            })
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(invalid());
        }
        if !qq_number(account) {
            return Err(io::Error::other("请指定有效的 QQ 发布账号"));
        }
        let token = std::env::var("ORCA_NAPCAT_TOKEN")
            .ok()
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 4096
                    && value.bytes().all(|b| b.is_ascii_graphic())
            })
            .ok_or_else(|| {
                io::Error::other("请通过 ORCA_NAPCAT_TOKEN 提供 NapCat HTTP 访问令牌")
            })?;
        let mut token = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| io::Error::other("NapCat 访问令牌格式无效"))?;
        token.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| io::Error::other("无法初始化 NapCat HTTP 客户端"))?;
        Ok(Self {
            client,
            base,
            token,
            account: account.into(),
        })
    }

    async fn request(&self, action: &str, params: Value) -> Option<Value> {
        let url = self.base.join(action).ok()?;
        let mut response = self
            .client
            .post(url)
            .header(reqwest::header::AUTHORIZATION, self.token.clone())
            .json(&params)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > 65536 - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        let reply: Value = serde_json::from_slice(&bytes).ok()?;
        (reply["status"] == "ok" && reply["retcode"].as_i64() == Some(0))
            .then(|| reply["data"].clone())
    }

    async fn verify_account(&self) -> io::Result<()> {
        let Some(login) = self.request("get_login_info", json!({})).await else {
            return Err(io::Error::other("无法核对 NapCat 登录账号"));
        };
        let account = &login["user_id"];
        if account.as_str() != Some(self.account.as_str())
            && account.as_u64() != self.account.parse::<u64>().ok()
        {
            return Err(io::Error::other("NapCat 当前登录账号与指定账号不符"));
        }
        Ok(())
    }

    pub(crate) async fn posts(&self, owner: &str) -> io::Result<Value> {
        if !qq_number(owner) {
            return Err(io::Error::other("请提供有效的空间主人 QQ 号"));
        }
        self.verify_account().await?;
        const PAGE: usize = 10;
        let invalid = || io::Error::other("NapCat 未返回有效的 QQ 空间说说列表");
        let data = self
            .request(
                "get_qzone_msg_list",
                json!({
                    "target_uin":owner, "pos":0, "num":PAGE
                }),
            )
            .await
            .ok_or_else(invalid)?;
        self.verify_account().await?;
        let items = data["msglist"]
            .as_array()
            .filter(|rows| rows.len() <= PAGE)
            .ok_or_else(invalid)?;
        let mut seen = std::collections::HashSet::new();
        let posts = items
            .iter()
            .filter_map(|item| {
                let tid = item["tid"].as_str().filter(|id| identifier(id))?;
                let content = item["content"].as_str()?;
                let time = item["time"].as_u64()?;
                if !seen.insert(tid) {
                    return None;
                }
                Some(json!({
                    "url":format!("https://user.qzone.qq.com/{owner}/mood/{tid}"),
                    "content":content.chars().take(1000).collect::<String>(),
                    "time":time,
                }))
            })
            .collect::<Vec<_>>();
        Ok(json!({"owner":owner,"omitted":items.len()-posts.len(),"posts":posts}))
    }
}

impl Publisher {
    pub fn connect(raw: &str, account: &str, target: Target) -> io::Result<Self> {
        Ok(Self {
            connection: Connection::connect(raw, account)?,
            target,
        })
    }

    pub async fn comments(&self, offset: u32) -> io::Result<Value> {
        if self.target.parent.is_some() {
            return Err(io::Error::other("读取评论请使用不带评论参数的说说链接"));
        }
        self.connection.verify_account().await?;
        const PAGE: usize = 20;
        let data = self
            .connection
            .request(
                "get_qzone_msg_detail",
                json!({
                    "tid":self.target.tid, "target_uin":self.target.owner, "pos":offset, "num":PAGE
                }),
            )
            .await
            .ok_or_else(|| io::Error::other("NapCat 未返回有效的 QQ 空间详情"))?;
        self.connection.verify_account().await?;
        comment_page(&self.target, &data, offset, PAGE)
    }

    pub async fn send(self, kind: &str, target: &str, body: &str) -> PublishOutcome {
        use PublishOutcome::*;
        if Target::parse(Some(kind), Some(target)).ok().as_ref() != Some(&self.target) {
            return Rejected;
        }
        if let Err(e) = self.connection.verify_account().await {
            eprintln!("{e}，未发送评论");
            return Rejected;
        }
        let mut params = json!({
            "tid": self.target.tid, "target_uin": self.target.owner, "content": body
        });
        if let Some((id, uin)) = &self.target.parent {
            params["comment_id"] = json!(id);
            params["comment_uin"] = json!(uin);
        }
        let Some(data) = self.connection.request("comment_qzone", params).await else {
            return Unknown;
        };
        if let Some((id, uin)) = &self.target.parent {
            let author = &data["parent_comment_uin"];
            if data["parent_comment_id"].as_str() != Some(id)
                || (author.as_str() != Some(uin) && author.as_u64() != uin.parse::<u64>().ok())
            {
                return Unknown;
            }
        }
        match data["comment_id"].as_str() {
            Some(id)
                if !id.trim().is_empty()
                    && id.len() <= 256
                    && !id.chars().any(char::is_control) =>
            {
                Confirmed(id.into())
            }
            _ => Unknown,
        }
    }
}

fn comment_page(target: &Target, data: &Value, offset: u32, page: usize) -> io::Result<Value> {
    let invalid = || io::Error::other("QQ 空间详情与请求不匹配或评论列表无效");
    if data["tid"] != target.tid {
        return Err(invalid());
    }
    let post = data["content"].as_str().ok_or_else(invalid)?;
    let items = data["comments"].as_array().ok_or_else(invalid)?;
    let total = data["comment_num"].as_u64().ok_or_else(invalid)?;
    if items.len() > page {
        return Err(invalid());
    }
    let base = format!(
        "https://user.qzone.qq.com/{}/mood/{}",
        target.owner, target.tid
    );
    let comments = items
        .iter()
        .filter_map(|item| {
            let id = item["comment_id"].as_str().filter(|id| identifier(id))?;
            let author = item["uin"].as_u64()?.to_string();
            if !qq_number(&author) {
                return None;
            }
            Some(json!({
                "target":format!("{base}?comment_id={id}&comment_uin={author}"),
                "author":item["name"].as_str()?.chars().take(128).collect::<String>(),
                "content":item["content"].as_str()?.chars().take(1000).collect::<String>(),
            }))
        })
        .collect::<Vec<_>>();
    let seen = u64::from(offset) + items.len() as u64;
    Ok(json!({
        "target":base, "content":post.chars().take(3000).collect::<String>(),
        "offset":offset, "comment_count":total, "omitted":items.len()-comments.len(),
        "next_offset":(items.len()==page && seen<total).then(|| u32::try_from(seen).ok()).flatten(),
        "comments":comments,
    }))
}
