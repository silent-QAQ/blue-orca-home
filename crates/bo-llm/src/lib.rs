//! OpenAI 兼容模型协议与有界流式解析。取消时直接丢弃请求 Future。

mod error;
mod message;
mod sse;
#[cfg(test)]
mod tests;

pub use error::Error;
use message::{Message, Options};
use reqwest::{Client, Response, Url, header, redirect};
use serde_json::{Value, json};
use std::{collections::HashSet, net::IpAddr};
use tokio::time::Duration;

const MAX_JSON: usize = 2 * 1024 * 1024;
const MAX_CATALOG: usize = 12 * 1024 * 1024;
const MAX_REQUEST: usize = 32 * 1024 * 1024;
const MAX_ERROR: usize = 16 * 1024;
const MAX_STREAM: usize = 16 * 1024 * 1024;

pub struct Endpoint {
    pub base_url: String,
    pub key: Vec<u8>,
    pub timeout_seconds: u16,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

impl Endpoint {
    fn url(&self, suffix: &str) -> Result<Url, Error> {
        let raw = &self.base_url;
        let authority = raw
            .split_once("://")
            .and_then(|(_, rest)| rest.split('/').next());
        if raw.len() > 2048
            || raw.contains('\\')
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            || authority.is_none_or(|a| a.is_empty() || a.contains('@'))
            || !(1..=600).contains(&self.timeout_seconds)
        {
            return Err(Error::Endpoint);
        }
        let mut url = Url::parse(raw).map_err(|_| Error::Endpoint)?;
        let host = url.host_str().ok_or(Error::Endpoint)?;
        if url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::Endpoint);
        }
        match url.scheme() {
            "https" => (),
            // 不经 DNS 解析 localhost，避免明文请求被 hosts 配置转发到非回环地址。
            "http" if host == "localhost" => url
                .set_host(Some("127.0.0.1"))
                .map_err(|_| Error::Endpoint)?,
            "http"
                if host
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback()) => {}
            _ => return Err(Error::Endpoint),
        }
        let path = format!("{}/{}", url.path().trim_end_matches('/'), suffix);
        url.set_path(&path);
        Ok(url)
    }

    /// Validated catalog URL, including the same loopback policy used for chat.
    pub fn models_url(&self) -> Result<Url, Error> {
        self.url("models")
    }

    async fn send(&self, body: Option<Value>) -> Result<Response, Error> {
        let url = self.url(if body.is_some() {
            "chat/completions"
        } else {
            "models"
        })?;
        let timeout = Duration::from_secs(u64::from(self.timeout_seconds));
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(timeout)
            .read_timeout(timeout)
            .build()?;
        let mut request = match body {
            Some(body) => {
                let bytes = serde_json::to_vec(&body).map_err(|_| Error::Request)?;
                if bytes.len() > MAX_REQUEST {
                    return Err(Error::TooLarge);
                }
                let accept = if body["stream"] == true {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                client
                    .post(url)
                    .header(header::ACCEPT, accept)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(bytes)
            }
            None => client.get(url).header(header::ACCEPT, "application/json"),
        };
        if !self.key.is_empty() {
            if self.key.len() > 8192 || !self.key.iter().all(u8::is_ascii_graphic) {
                return Err(Error::InvalidKey);
            }
            request =
                request.bearer_auth(std::str::from_utf8(&self.key).map_err(|_| Error::InvalidKey)?);
        }
        let mut response = request.send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if status.is_redirection() || matches!(status.as_u16(), 401 | 403) {
            return Err(Error::classify(status.as_u16(), &[]));
        }
        let mut sample = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            sample.extend_from_slice(&chunk[..chunk.len().min(MAX_ERROR - sample.len())]);
            if sample.len() == MAX_ERROR {
                break;
            }
        }
        Err(Error::classify(status.as_u16(), &sample))
    }

    async fn response_bytes(&self, body: Option<Value>, limit: usize) -> Result<Vec<u8>, Error> {
        let mut response = self.send(body).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > limit - bytes.len() {
                return Err(Error::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn json(&self, body: Option<Value>) -> Result<Value, Error> {
        let bytes = self.response_bytes(body, MAX_JSON).await?;
        let object: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Format)?;
        if !object["error"].is_null() {
            return Err(Error::classify(200, &bytes));
        }
        Ok(object)
    }

    pub async fn models(&self) -> Result<Vec<String>, Error> {
        // WorkBuddy 的目录还含价格、能力、说明等大块元数据，只保留模型 ID。
        #[derive(serde::Deserialize)]
        struct Catalog {
            data: Option<Vec<Entry>>,
            error: Option<serde::de::IgnoredAny>,
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            id: String,
        }
        let bytes = self.response_bytes(None, MAX_CATALOG).await?;
        let response: Catalog = serde_json::from_slice(&bytes).map_err(|_| Error::Format)?;
        if response.error.is_some() {
            return Err(Error::classify(200, &bytes));
        }
        let list = response.data.ok_or(Error::Format)?;
        if list.len() > 10000 {
            return Err(Error::TooLarge);
        }
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for entry in &list {
            let id = entry.id.as_str();
            if id.trim().is_empty() || id.chars().any(char::is_control) {
                return Err(Error::Format);
            }
            if seen.insert(id) {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }

    pub async fn probe(&self, model: &str) -> Result<(), Error> {
        if model.trim().is_empty() {
            return Err(Error::Request);
        }
        let result = self
            .json(Some(json!({
                "model": model, "stream": false, "max_tokens": 16,
                "messages": [{"role": "user", "content": "Reply OK"}]
            })))
            .await?;
        let message = &result["choices"][0]["message"];
        if !["content", "reasoning_content", "reasoning"]
            .iter()
            .any(|&key| message[key].is_string())
        {
            return Err(Error::Format);
        }
        Ok(())
    }

    /// 回调只用于展示增量，只有成功返回的完整消息可用于工具执行或提交历史。
    pub async fn stream(
        &self,
        mut body: Value,
        mut on_delta: impl FnMut(&str, &str) + Send,
    ) -> Result<Value, Error> {
        let options = Options::prepare(&mut body)?;
        let mut response = self.send(Some(body)).await?;
        let mut decoder = sse::Decoder::default();
        let mut message = Message::default();
        let mut remaining = MAX_STREAM;
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            if e.is_timeout() {
                Error::Timeout
            } else {
                Error::Interrupted
            }
        })? {
            if chunk.len() > remaining {
                return Err(Error::TooLarge);
            }
            remaining -= chunk.len();
            if decoder.push(&chunk, |event| {
                message.update(event, &options, &mut on_delta)
            })? {
                return message.finish(&options);
            }
        }
        if decoder.eof()? {
            message.finish(&options)
        } else {
            Err(Error::Interrupted)
        }
    }
}
